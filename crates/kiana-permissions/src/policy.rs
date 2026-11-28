//! 权限策略与决策引擎。

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};

use kiana_core::json::stringify_js_value;
use serde_json::{Map, Value};

use crate::command;
use crate::domain::normalize_domain_host;
use crate::mode::PermissionMode;
use crate::path_glob::{CompiledGlob, GlobRoots, PathGlobPattern, compile, parse_glob};
use crate::read_only::{ReadOnlyShellConfig, ReadOnlyShellDecision, classify_read_only_shell};
use crate::request::{ActionKind, PermissionRequest, path_is_inside};
use crate::rule_parse::{
    RULE_DIAGNOSTIC_RAW_LIMIT, RuleDiagnostic, RuleDisposition, RuleParseOutcome, RuleSeverity,
    parse_rule_spec,
};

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
/// 只对简单命令生效（见 [`crate::command`]）。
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
    /// 会生成一条精确命令规则。匹配使用调用方传入的原始命令文本（含
    /// `shellCommandPrefix`），并要求两侧 `trim` 后完全相等。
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
    /// 归一化后的 argv 与规则**完全相等**——不是前缀，也不支持通配，并且只对单一简单
    /// 命令生效（复合命令、重定向、命令替换没有单一 argv）。
    ///
    /// 与 [`Self::ExactCommand`] 的区别：后者比较原始命令文本，`python3 'script.py'`
    /// 与 `python3 script.py` 不相等；本规则按词法归一化后比较，引号/空白差异不影响。
    ///
    /// Allow 型规则可以覆盖「内联解释器脚本」这一类分析不完整：用户批准的就是这段
    /// 字面代码。变量展开等其它分析不完整、网络访问、危险命令与不可信 shell 分析仍
    /// 不可覆盖，见 [`precise_allow_rule_blocked`]。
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

/// Allow 型规则不能覆盖的安全事实：无法证明范围的命令、网络访问、危险命令与
/// 内联解释器脚本。Ask/Deny 规则不受影响（拒绝只会收窄权限）。
fn allow_rule_blocked(request: &PermissionRequest) -> bool {
    request.analysis_incomplete
        || request.network
        || request.is_dangerous()
        || request
            .shell
            .as_ref()
            .is_some_and(|shell| !shell.is_trustworthy())
        || crate::command::has_inline_interpreter_script(&request.command_tokens)
}

/// [`PermissionRule::ExactArgv`] 的 Allow 规则不能覆盖的安全事实。
///
/// 比 [`allow_rule_blocked`] 少了内联解释器脚本：用户批准的就是这段字面代码。只有明确来自
/// 内联脚本的 `analysis_incomplete` 才可覆盖；变量展开、包装器与动态命令构造仍须询问。
fn precise_allow_rule_blocked(request: &PermissionRequest) -> bool {
    request.network
        || request.is_dangerous()
        || request
            .shell
            .as_ref()
            .is_some_and(|shell| !shell.is_trustworthy())
        || (request.analysis_incomplete
            && (!command::has_inline_interpreter_script(&request.command_tokens)
                || command::analyze_words(&request.command_tokens) != request.command_tokens
                || request.command.as_deref().is_some_and(|command| {
                    crate::shell::has_dynamic_shell_syntax(command, request_shell_kind(request))
                })))
}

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

    /// 规则的 JSON 形态（写回 settings 用），与 [`rule_from_settings_value_with_diagnostics`] 互逆。
    pub fn to_settings_value(&self) -> serde_json::Value {
        let reason = self.reason().map(str::to_string);
        match self {
            Self::Tool {
                pattern, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "tool": pattern,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::CommandPrefix {
                tokens, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "command": tokens,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::PathPrefix {
                prefix,
                actions,
                decision,
                ..
            } => {
                let mut value = serde_json::json!({
                    "path": prefix,
                    "decision": decision.as_str(),
                });
                if let Some(actions) = actions {
                    value["actions"] = serde_json::to_value(actions).unwrap_or_default();
                }
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::PathGlob {
                pattern, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "glob": pattern.source(),
                    "actions": pattern.actions(),
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::Domain { host, decision, .. } => {
                let mut value = serde_json::json!({
                    "domain": host,
                    "decision": decision.as_str(),
                });
                if host.starts_with("*.") {
                    value["tool"] = Value::String("web_fetch".into());
                }
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::ExactCommand {
                command, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "command": command,
                    "exact": true,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::CommandWildcard {
                pattern, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "command": pattern,
                    "wildcard": true,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::ExactArgv { argv, decision, .. } => {
                // 只写 `argv`：旧版本解析器不认这个键，会丢弃整条规则（fail-closed），
                // 而不是把窄规则误读成前缀规则。
                let mut value = serde_json::json!({
                    "argv": argv,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::Approved { rule, builtin } => {
                let mut value = rule.to_settings_value();
                if let Some(object) = value.as_object_mut() {
                    object.insert("approved".to_string(), serde_json::Value::Bool(true));
                    object.insert(
                        "origin".to_string(),
                        serde_json::Value::String(
                            if *builtin { "builtin" } else { "custom" }.into(),
                        ),
                    );
                }
                value
            }
        }
    }

    /// Tool 规则是否匹配一个虚拟操作的工具名（`read_file` 等）。
    ///
    /// 只用于 Deny/Ask：virtual operations 是 shell 的等价操作，允许它们走 Tool 的
    /// Allow 规则会扩大权限，因此 Allow 仍只按真实工具名匹配。
    ///
    /// 虚拟操作名来自参考设计的 `read_file`/`write_file`/...；Kiana 的内建工具实际
    /// 叫 `read`/`write`/`ls`，所以 Deny/Ask 同时接受这两套名字（`edit` 是写工具的
    /// 同义名）。否则“拒绝 read 工具”不会约束 `cat file`。
    fn matches_virtual_tool(&self, tool_name: &str) -> bool {
        match self {
            Self::Tool { pattern, .. } => {
                tool_matches(pattern, tool_name)
                    || virtual_tool_aliases(tool_name)
                        .iter()
                        .any(|alias| tool_matches(pattern, alias))
            }
            Self::CommandPrefix { .. }
            | Self::PathPrefix { .. }
            | Self::PathGlob { .. }
            | Self::Domain { .. }
            | Self::ExactCommand { .. }
            | Self::CommandWildcard { .. }
            | Self::ExactArgv { .. }
            | Self::Approved { .. } => false,
        }
    }

    /// 这条规则是否命中一次请求。
    ///
    /// 规则匹配是纯函数，供引擎与需要预览规则效果的调用方（UI/测试）使用。
    /// Allow 型命令规则只对单一简单命令生效；Ask/Deny 会扫描复合命令的每一段。
    pub fn matches(&self, request: &PermissionRequest) -> bool {
        match self {
            Self::Tool {
                pattern, decision, ..
            } => {
                // SEC-02：Allow 型工具规则不能覆盖无法静态判定范围、网络访问或
                // 解释器脚本；Ask/Deny 型规则仍然匹配（拒绝只会收窄权限）。
                if *decision == RuleDecision::Allow && allow_rule_blocked(request) {
                    false
                } else {
                    tool_matches(pattern, &request.tool_name)
                }
            }
            Self::CommandPrefix {
                tokens, decision, ..
            } => {
                if request.action != ActionKind::Execute {
                    return false;
                }
                match decision {
                    // Allow 只对真正的简单命令生效，且**不剥包装器**：
                    // `npm test` 的 Allow 不应连带放行 `sudo npm test`（提权变体）。
                    // 分析不完整（嵌套超限）时路径/命令集合不可信，Allow 一律失效。
                    RuleDecision::Allow => {
                        !allow_rule_blocked(request)
                            && request.simple_command
                            && single_simple_command_words(request).is_some_and(|words| {
                                command::command_starts_with_raw(words, tokens)
                            })
                    }
                    // Ask/Deny 保守处理：复合命令里任一段命中就按规则处理（同时比较原始词
                    // 与剥掉 `sudo`/`env` 等包装后的词），否则 `echo hi; rm -rf ~` 或
                    // `sudo rm -rf ~` 会绕过规则。PowerShell 用同一方言重新分段：
                    // POSIX 会把 `\;` 当成转义，漏掉它后面的第二条语句。
                    RuleDecision::Ask | RuleDecision::Deny => {
                        command::any_segment_starts_with_kind(
                            request.command.as_deref().unwrap_or_default(),
                            tokens,
                            request_shell_kind(request),
                        )
                    }
                }
            }
            Self::PathPrefix {
                prefix,
                actions,
                decision,
                ..
            } => {
                if let Some(actions) = actions
                    && !actions.contains(&request.action)
                {
                    return false;
                }
                if !prefix.is_absolute() {
                    // 缺少有效前缀时，Allow 不匹配，Deny/Ask 按动作保守匹配。
                    return !matches!(decision, RuleDecision::Allow);
                }
                let inside =
                    |path: &std::path::PathBuf| path_is_inside(path, std::slice::from_ref(prefix));
                match decision {
                    // Allow 必须覆盖全部**写入**路径：`touch /ws/ok && echo x > /root/.bashrc`
                    // 里只要有一个路径在外部，就不能整条命令放行。读取路径不参与
                    // （工作区写策略通常允许读区外文件）。
                    RuleDecision::Allow => {
                        !allow_rule_blocked(request)
                            && !request.paths.is_empty()
                            && request.paths.iter().all(inside)
                    }
                    // Ask/Deny 保守处理：任一读取或写入路径命中就按规则处理。
                    // 分析不完整时路径集合不可信（`cd /x && echo > rel` 里的目标
                    // 并不是会话 cwd 下的 `rel`），无法证明「没有命中」，只能按
                    // 命中处理（fail-closed）。
                    RuleDecision::Ask | RuleDecision::Deny => {
                        request.analysis_incomplete
                            || request.paths.iter().any(inside)
                            || request.read_paths.iter().any(inside)
                    }
                }
            }
            Self::PathGlob {
                pattern, decision, ..
            } => {
                let actions = pattern.actions();
                let action_matches = actions.contains(&request.action);
                let is_execute = request.action == ActionKind::Execute;
                let read = actions.contains(&ActionKind::Read);
                let write = actions.contains(&ActionKind::Write);
                if (!action_matches && !is_execute) || (!read && !write) {
                    return false;
                }
                let use_paths = write || (read && request.action == ActionKind::Read);
                let mut paths = request
                    .paths
                    .iter()
                    .filter(|_| use_paths)
                    .chain(request.read_paths.iter().filter(|_| read));
                match decision {
                    RuleDecision::Allow => {
                        matches!(request.action, ActionKind::Read | ActionKind::Write)
                            && pattern.is_compiled()
                            && !allow_rule_blocked(request)
                            && paths.next().is_some_and(|first| {
                                pattern.matches_allowed_path(first)
                                    && paths.all(|path| pattern.matches_allowed_path(path))
                            })
                    }
                    RuleDecision::Ask | RuleDecision::Deny => {
                        if is_execute && request.analysis_incomplete {
                            return true;
                        }
                        if !pattern.is_compiled() {
                            return action_matches || paths.next().is_some();
                        }
                        paths.any(|path| pattern.matches_path(path))
                    }
                }
            }
            Self::Domain { host, decision, .. } => {
                let Ok(pattern) = validate_domain_pattern(host) else {
                    return *decision != RuleDecision::Allow
                        && is_web_fetch_tool(&request.tool_name);
                };
                let content_host = domain_content_host(request);
                let mut hosts = request
                    .hosts
                    .iter()
                    .map(String::as_str)
                    .chain(content_host.as_deref());
                let matches = |target| domain_matches(&pattern, target);
                match (decision, request.action) {
                    (RuleDecision::Allow, ActionKind::Network) => {
                        !allow_rule_blocked(request)
                            && hosts.next().is_some_and(matches)
                            && hosts.all(matches)
                    }
                    (RuleDecision::Ask | RuleDecision::Deny, ActionKind::Network) => {
                        hosts.any(matches)
                    }
                    (RuleDecision::Ask | RuleDecision::Deny, ActionKind::Execute) => {
                        request.analysis_incomplete || hosts.any(matches)
                    }
                    _ => false,
                }
            }
            Self::ExactCommand {
                command, decision, ..
            } => {
                request.action == ActionKind::Execute
                    && (*decision != RuleDecision::Allow || !allow_rule_blocked(request))
                    && request
                        .command
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|actual| actual == command.trim())
            }
            Self::CommandWildcard {
                pattern, decision, ..
            } => {
                if request.action != ActionKind::Execute {
                    return false;
                }
                match decision {
                    // Allow：只对单一简单命令生效；复合命令里的任一段不能借用通配规则。
                    RuleDecision::Allow => {
                        !allow_rule_blocked(request)
                            && request.simple_command
                            && request
                                .shell
                                .as_ref()
                                .map_or(true, |shell| shell.is_simple())
                            && request.command.as_deref().is_some_and(|command| {
                                crate::shell::command_pattern_matches(pattern, command)
                            })
                    }
                    // Ask/Deny：复合命令/包装器/替换里的任一段命中就按规则处理。
                    RuleDecision::Ask | RuleDecision::Deny => {
                        command::any_segment_matches_wildcard_kind(
                            request.command.as_deref().unwrap_or_default(),
                            pattern,
                            request_shell_kind(request),
                        )
                    }
                }
            }
            Self::ExactArgv { argv, decision, .. } => {
                if request.action != ActionKind::Execute {
                    return false;
                }
                // 只匹配「可执行文件 + 参数序列完全相等」的单一简单命令：不是前缀、
                // 不支持通配；复合命令/重定向/命令替换没有单一 argv，一律不匹配。
                let Some(words) = single_simple_command_words(request) else {
                    return false;
                };
                if words.is_empty() || words != argv.as_slice() {
                    return false;
                }
                match decision {
                    // Allow：可以覆盖内联解释器脚本（用户批准的就是这段字面代码），
                    // 但变量展开、网络、危险命令与不可信 shell 不可覆盖。
                    RuleDecision::Allow => !precise_allow_rule_blocked(request),
                    // Ask/Deny 只会收窄权限，不受安全事实影响。
                    RuleDecision::Ask | RuleDecision::Deny => true,
                }
            }
            // 审批规则只在生成它的工具来源上生效：同名自定义工具不能借用内建工具的批准
            // （反之亦然）。来源不一致时规则完全不匹配，Deny/Ask 也不会被错误收窄。
            Self::Approved { rule, builtin } => {
                if request.builtin != *builtin {
                    return false;
                }
                // SEC-02：「总是允许」是对一条可判定命令的批准，不是对不可静态
                // 判定范围的一类命令的授权。`cat $KUBECONFIG` 的变量值在批准后
                // 被替换成任意路径，必须重新 Ask。
                //
                // 精确 argv 规则只对内联脚本例外：变量展开不是可批准的字面代码，
                // 网络/危险命令/不可信 shell 同样不可覆盖（见 precise_allow_rule_blocked）。
                let blocked = match rule.as_ref() {
                    Self::ExactArgv {
                        decision: RuleDecision::Allow,
                        ..
                    } => precise_allow_rule_blocked(request),
                    Self::Tool { .. }
                    | Self::CommandPrefix { .. }
                    | Self::PathPrefix { .. }
                    | Self::PathGlob { .. }
                    | Self::Domain { .. }
                    | Self::ExactCommand { .. }
                    | Self::CommandWildcard { .. }
                    | Self::ExactArgv {
                        decision: RuleDecision::Ask | RuleDecision::Deny,
                        ..
                    }
                    | Self::Approved { .. } => allow_rule_blocked(request),
                };
                !blocked && rule.matches(request)
            }
        }
    }

    fn reason(&self) -> Option<&str> {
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

fn is_web_fetch_tool(tool: &str) -> bool {
    tool.eq_ignore_ascii_case("web_fetch") || tool.eq_ignore_ascii_case("webfetch")
}

fn valid_domain_labels(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn validate_domain_pattern(pattern: &str) -> Result<String, &'static str> {
    let wildcard = pattern.strip_prefix("*.");
    let host = wildcard.unwrap_or(pattern);
    if host.contains('*') {
        return Err("域名通配符只能使用 *.example.com 形式");
    }
    if host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("域名规则不能包含空白或控制字符");
    }
    if host.contains(['/', '?', '#', '\\', '%', '@']) {
        return Err("域名规则只能包含主机名或 IP 地址");
    }
    // 精确规则保留 WP04 的数字端口和 IPv6 写法。
    let label_source = host
        .rsplit_once(':')
        .filter(|(name, port)| {
            !name.contains(':')
                && !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map_or(host, |(name, _)| name);
    if label_source.ends_with(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}']) {
        return Err("域名规则不能以空标签结尾");
    }
    let normalized = normalize_domain_host(host).map_err(|error| error.message())?;
    if host.starts_with('[') && !normalized.contains(':') {
        return Err("域名规则的方括号只用于 IPv6 地址");
    }
    if normalized.parse::<std::net::IpAddr>().is_ok() {
        if wildcard.is_some() {
            return Err("域名通配符只能匹配 DNS 子域名");
        }
    } else if !valid_domain_labels(&normalized) {
        return Err("域名规则包含无效的 DNS 标签");
    }
    if wildcard.is_some() {
        if host.contains(':') {
            return Err("域名通配符不能包含端口");
        }
        Ok(format!("*.{normalized}"))
    } else {
        Ok(normalized)
    }
}

fn domain_matches(pattern: &str, host: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix('*') {
        let Some((prefix, tail)) = host
            .len()
            .checked_sub(suffix.len())
            .and_then(|start| host.split_at_checked(start))
        else {
            return false;
        };
        tail.eq_ignore_ascii_case(suffix) && valid_domain_labels(prefix)
    } else {
        pattern.eq_ignore_ascii_case(host)
    }
}

fn domain_content_host(request: &PermissionRequest) -> Option<String> {
    if request.action != ActionKind::Network
        || request.tool_name != "web_fetch"
        || !request.hosts.is_empty()
        || request.args.get("url").is_some()
        || request.args.get("urls").is_some()
    {
        return None;
    }
    let content = request
        .args
        .as_str()
        .or_else(|| request.args.get("content")?.as_str())?;
    let host = content.strip_prefix("domain:")?;
    if host.contains('*') {
        return None;
    }
    validate_domain_pattern(host).ok()
}

/// 请求使用的 shell 方言；手工构造（没有 shell 分析）的请求按 POSIX 处理。
fn request_shell_kind(request: &PermissionRequest) -> crate::shell::ShellKind {
    request
        .shell
        .as_ref()
        .map(|shell| shell.kind)
        .unwrap_or_default()
}

/// Allow 前缀规则可用的词序列：单一简单命令的词。
fn single_simple_command_words(request: &PermissionRequest) -> Option<&[String]> {
    match &request.shell {
        Some(shell) if shell.is_simple() => shell
            .subcommands
            .first()
            .map(|subcommand| subcommand.words.as_slice()),
        Some(_) => None,
        // 手工构造的请求没有 shell 分析时退回旧字段。
        None => request
            .simple_command
            .then_some(request.command_tokens.as_slice()),
    }
}

/// 虚拟操作对应的 Kiana 内建工具名（Deny/Ask 匹配用）。
fn virtual_tool_aliases(tool_name: &str) -> &'static [&'static str] {
    match tool_name {
        "read_file" => &["read"],
        "write_file" => &["write", "edit"],
        "list_directory" => &["ls"],
        _ => &[],
    }
}

/// 用一个决策类别去匹配 shell 的 virtual operations（只用于 Deny/Ask）。
fn virtual_operation_rule(
    policy: &PermissionPolicy,
    request: &PermissionRequest,
    decision: RuleDecision,
) -> Option<String> {
    let shell = request.shell.as_ref()?;
    for operation in shell.virtual_operations(&request.cwd) {
        let tool_name = operation.tool_name();
        if let Some(rule) = policy
            .rules
            .iter()
            .find(|rule| rule.decision() == decision && rule.matches_virtual_tool(tool_name))
        {
            return Some(rule.reason().map_or_else(
                || {
                    format!(
                        "Virtual operation '{tool_name}' from shell command matched a {} rule for tool '{}'.",
                        decision.as_str(),
                        request.tool_name
                    )
                },
                str::to_string,
            ));
        }
    }
    None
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
    session_allow: Mutex<HashSet<String>>,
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
}

impl PermissionEngine {
    /// 用策略构造。
    pub fn new(policy: PermissionPolicy) -> Self {
        Self::build(policy, Vec::new(), Vec::new())
    }

    fn build(
        mut policy: PermissionPolicy,
        parse_diagnostics: Vec<RuleDiagnostic>,
        mut rule_keys: Vec<Option<String>>,
    ) -> Self {
        rule_keys.resize(policy.rules.len(), None);
        let glob_home = crate::sensitive::home_dir();
        let mut glob_diagnostics = Vec::new();
        Self::normalize_rule_paths(
            &mut policy,
            glob_home.as_deref(),
            &mut glob_diagnostics,
            0,
            &rule_keys,
            &parse_diagnostics,
        );
        Self {
            policy: RwLock::new(policy),
            read_only_shell: RwLock::new(ReadOnlyShellConfig::default()),
            session_allow: Mutex::new(HashSet::new()),
            glob_home,
            glob_diagnostics: Mutex::new(glob_diagnostics),
            parse_diagnostics: Mutex::new(parse_diagnostics),
            rule_keys: Mutex::new(rule_keys),
            bypass_disabled: false,
            block_reads_outside_workspace: false,
            block_writes_outside_workspace: false,
            deny_instead_of_prompting: false,
        }
    }

    /// 显式设置 glob 的主目录，并用新的主目录重新编译路径 glob。
    pub fn with_glob_home(mut self, home: Option<PathBuf>) -> Self {
        self.glob_home = home;
        let policy = self
            .policy
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let keys = self
            .rule_keys
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let diagnostics = self
            .glob_diagnostics
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let parse_diagnostics = self
            .parse_diagnostics
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::compile_rule_paths(
            policy,
            self.glob_home.as_deref(),
            diagnostics,
            0,
            keys,
            parse_diagnostics,
        );
        self.clear_session_allow();
        self
    }

    /// 使用显式工作区根解析前缀和新增规则；从头处理时替换旧诊断。
    fn normalize_rule_paths(
        policy: &mut PermissionPolicy,
        home: Option<&Path>,
        diagnostics: &mut Vec<RuleDiagnostic>,
        first_rule: usize,
        keys: &[Option<String>],
        parse_diagnostics: &[RuleDiagnostic],
    ) {
        if let Some((base, additional)) = policy.workspace_roots.split_first_mut() {
            *base = crate::request::resolve_rule_path(None, base);
            if base.is_absolute() {
                for root in additional {
                    *root = crate::request::resolve_rule_path(Some(base), root);
                }
                policy.workspace_roots.retain(|root| root.is_absolute());
            } else {
                // 空根不能交给边界判断或沙箱，也不能让附加目录代替主工作区根。
                policy.workspace_roots.clear();
            }
        }
        let base = policy.workspace_roots.first().map(PathBuf::as_path);
        for rule in &mut policy.rules[first_rule..] {
            let rule = Self::underlying_rule(rule);
            if let PermissionRule::PathPrefix { prefix, .. } = rule {
                let resolved = crate::request::resolve_rule_path(base, prefix);
                if resolved.is_absolute() {
                    *prefix = resolved;
                }
            }
        }
        Self::compile_rule_paths(
            policy,
            home,
            diagnostics,
            first_rule,
            keys,
            parse_diagnostics,
        );
    }

    fn underlying_rule(mut rule: &mut PermissionRule) -> &mut PermissionRule {
        while let PermissionRule::Approved { rule: inner, .. } = rule {
            rule = inner;
        }
        rule
    }

    /// 为外部构造的规则（如技能激活规则）编译路径 glob。
    ///
    /// 引擎构造时只编译策略里已有的规则。激活规则在匹配前需要补一次编译，
    /// 因为 `PathGlobPattern` 没有匹配器时无法命中任何路径。
    pub fn compile_rule_globs(&self, rules: &mut [PermissionRule]) {
        let policy = self
            .policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let roots = GlobRoots {
            workspace_root: policy.workspace_roots.first().map(PathBuf::as_path),
            home: self.glob_home.as_deref(),
        };
        for rule in rules {
            if let PermissionRule::PathGlob { pattern, .. } = Self::underlying_rule(rule)
                && pattern.is_unparsed()
            {
                pattern.set_compiled(
                    compile(pattern, &roots).unwrap_or_else(|_| CompiledGlob::invalid()),
                );
            }
        }
    }

    fn compile_rule_paths(
        policy: &mut PermissionPolicy,
        home: Option<&Path>,
        diagnostics: &mut Vec<RuleDiagnostic>,
        first_rule: usize,
        keys: &[Option<String>],
        parse_diagnostics: &[RuleDiagnostic],
    ) {
        if first_rule == 0 {
            diagnostics.clear();
        }
        let roots = GlobRoots {
            workspace_root: policy.workspace_roots.first().map(PathBuf::as_path),
            home,
        };
        for (index, rule) in policy.rules.iter_mut().enumerate().skip(first_rule) {
            if let PermissionRule::PathGlob {
                pattern, decision, ..
            } = Self::underlying_rule(rule)
            {
                let key_path = keys[index].as_deref();
                let already_reported = |code: &str| {
                    key_path.is_some_and(|key| {
                        parse_diagnostics
                            .iter()
                            .any(|diagnostic| diagnostic.key_path == key && diagnostic.code == code)
                    })
                };
                if let Some(mut diagnostic) = pattern.unsupported_actions_diagnostic()
                    && !already_reported(&diagnostic.code)
                    && (key_path.is_some()
                        || !parse_diagnostics.iter().any(|parsed| {
                            parsed.code == diagnostic.code && parsed.raw == diagnostic.raw
                        }))
                {
                    diagnostic.key_path = key_path.unwrap_or_default().to_owned();
                    diagnostics.push(diagnostic);
                }
                if pattern.is_unparsed() && already_reported("invalid-glob") {
                    pattern.set_compiled(CompiledGlob::invalid());
                    continue;
                }
                let compiled = compile(pattern, &roots).unwrap_or_else(|mut diagnostic| {
                    if *decision != RuleDecision::Allow {
                        diagnostic.disposition = RuleDisposition::DowngradedToToolWide;
                    } else if diagnostic.code == "invalid-glob" {
                        diagnostic.severity = RuleSeverity::Warning;
                    }
                    if !already_reported(&diagnostic.code) {
                        diagnostic.key_path = key_path.unwrap_or_default().to_owned();
                        diagnostics.push(diagnostic);
                    }
                    CompiledGlob::invalid()
                });
                pattern.set_compiled(compiled);
            }
        }
    }

    /// 从 settings、命令行 flags 与环境变量构造。
    ///
    /// `settings` 是 `settings.json` 里的 `permissions` 对象（工厂最外层，识别
    /// `mode`/`rules`/`allow`/`deny`/`addDirs`/`workspaceRoots` 等字段）；`flags` 是
    /// 命令行覆盖。
    ///
    /// `disableBypassPermissionsMode`（camel/snake，`true` 或 `"disable"`）为真时，
    /// 引擎拒绝进入 `bypass`：settings 里的 `mode: "bypass"` 被降级为 `default`，
    /// `--permission-mode bypass` 与运行期 [`PermissionEngine::set_mode`] 同样被忽略。
    ///
    /// 返回 `None` 表示显式关闭权限检查（settings 或环境变量写 `off`），此时调用方应
    /// 保持与引入权限层之前相同的行为。
    ///
    /// 例外：`disableBypassPermissionsMode` 为真时，同层的 `mode: "off"` 被解释为
    /// `default`（fail-closed），仍然创建引擎。managed policy 必须压过用户/项目层的
    /// 关闭请求，否则 managed deny/allow 规则不会被执行。
    pub fn from_settings_and_flags(
        cwd: impl AsRef<Path>,
        settings: Option<&serde_json::Value>,
        flags: &PermissionFlags,
    ) -> Option<Self> {
        let cwd = cwd.as_ref();
        // managed policy 把 `disableBypassPermissionsMode` 强制写进有效 `permissions`
        // 对象后，由 `from_settings_and_flags` 统一转成引擎标志。
        //
        // 该键存在时 `mode: "off"` **不能**整体关闭权限层：managed policy 的 deny/allow
        // 规则与 bypass 降级都必须继续生效（`settings_engine` 把 off 解释为 default）。
        // 否则用户层（或受信项目层）只要写一个 `mode: "off"` 就能绕过 managed 策略。
        let bypass_disabled = settings.is_some_and(settings_disable_bypass);
        let engine = match Self::settings_engine(cwd, settings) {
            // settings 明确关闭：只有命令行显式给出模式时才重新启用（命令行是更高的层）。
            Some(None) => flags
                .mode
                .map(|mode| Self::new(PermissionPolicy::new(mode, cwd))),
            Some(Some(engine)) => Some(engine),
            // 没有 settings 配置时回退到环境变量。
            None => match Self::from_env(cwd) {
                Some(engine) => Some(engine),
                None => {
                    // 环境变量也没启用；只有命令行显式要求时才创建引擎。
                    if flags.mode.is_none()
                        && flags.allow.is_empty()
                        && flags.deny.is_empty()
                        && flags.ask.is_empty()
                        && flags.add_dirs.is_empty()
                    {
                        return None;
                    }
                    Some(Self::new(PermissionPolicy::new(
                        flags.mode.unwrap_or_default(),
                        cwd,
                    )))
                }
            },
        };
        engine.map(|engine| engine.with_flags_and_bypass(flags, bypass_disabled))
    }

    /// 配置（settings 优先，其次环境变量）是否**显式关闭**权限检查。
    ///
    /// 与 [`Self::from_settings_and_flags`] 的区别：返回 `false` 只表示「没有显式关闭」，
    /// 不代表已经启用。CLI 的 `--allow/--deny/--ask/--add-dir` 据此判断能否创建引擎：
    /// 关闭时只有 `--permission-mode` 可以重新启用。
    pub fn configuration_disables(
        cwd: impl AsRef<Path>,
        settings: Option<&serde_json::Value>,
    ) -> bool {
        // 与 `from_settings_and_flags` 使用完全相同的判定：settings 里「有效配置」
        // （模式、规则、边界或额外目录）优先；空对象继续看环境变量。
        match Self::settings_engine(cwd.as_ref(), settings) {
            Some(engine) => engine.is_none(),
            None => {
                let off = |raw: &str| {
                    matches!(
                        raw.trim().to_ascii_lowercase().as_str(),
                        "off" | "disabled" | "none" | "false" | "0"
                    )
                };
                for name in ["KIANA_PERMISSIONS", "KIANA_PERMISSION_MODE"] {
                    let Some(value) = std::env::var_os(name) else {
                        continue;
                    };
                    let text = value.to_string_lossy();
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    return off(text);
                }
                false
            }
        }
    }

    /// 把 settings 里的 `permissions` 对象解析成引擎。
    ///
    /// 识别字段：
    /// - `mode` / `defaultMode`: `read-only` / `default` / `accept-edits` / `bypass` /
    ///   `off`（未知值按 `default`，保持 fail-closed；两者同时出现时 `mode` 优先）；
    /// - `rules`: 规则数组，每条支持 `{tool, decision, reason}`、`{command: [...], decision,
    ///   reason}`、`{path, decision, reason}`，也接受 `{allow: [...]}` / `{deny: [...]}` /
    ///   `{ask: [...]}` 简写；
    /// - `addDirs` / `workspaceRoots` / `additionalDirectories`: 额外可写根；
    /// - `disableBypassPermissionsMode` / `disable_bypass_permissions_mode`: 只作为
    ///   “需要创建引擎”的信号；真正的降级在 [`Self::from_settings_and_flags`] 里。
    ///
    /// 外层 `None` 表示没有配置，`Some(None)` 表示配置为 `off`。
    ///
    /// `off` 与 `disableBypassPermissionsMode` 同时出现时**不**返回 `Some(None)`：
    /// managed 的禁用键要求权限层继续存在，`off` 被解释为 `default`（继续解析
    /// 同层的 rules，并让 `from_settings_and_flags` 应用 bypass 降级）。
    fn settings_engine(cwd: &Path, settings: Option<&serde_json::Value>) -> Option<Option<Self>> {
        let Some(value) = settings else {
            return None;
        };
        if value.is_null() {
            return None;
        }
        let Some(object) = value.as_object() else {
            // 形状不对：不能当成「未配置」从而把权限层整个关掉。按 default 模式
            // fail-closed，用户修正 settings 之前仍然需要逐次批准。
            return Some(Some(Self::new(PermissionPolicy {
                mode: PermissionMode::Default,
                workspace_roots: vec![cwd.to_path_buf()],
                rules: Vec::new(),
            })));
        };
        // `defaultMode` 是 Claude Code/managed policy 的拼写；`mode` 是本项目的拼写。
        // 两者同时出现时 `mode` 优先（更具体的字段），否则 managed policy 里写下的
        // `defaultMode: "read-only"` 会被静默忽略、整个权限层保持关闭。
        let mode_value = object
            .get("mode")
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                object
                    .get("defaultMode")
                    .and_then(serde_json::Value::as_str)
            });
        let mut roots = vec![cwd.to_path_buf()];
        // `additionalDirectories` 是配置层认可的额外可写根（strict schema 与分层合并
        // 都接受它）；不在这里读取会让它成为一条静默失效的配置。
        for key in ["addDirs", "workspaceRoots", "additionalDirectories"] {
            if let Some(list) = object.get(key).and_then(serde_json::Value::as_array) {
                roots.extend(
                    list.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(PathBuf::from),
                );
            }
        }
        let mut rules = Vec::new();
        let mut rule_keys = Vec::new();
        let mut parse_diagnostics = Vec::new();
        let mut record = |outcome: RuleParseOutcome, key_path: String| {
            if let Some(rule) = outcome.rule {
                rules.push(rule);
                rule_keys.push(Some(key_path));
            }
            parse_diagnostics.extend(outcome.diagnostics);
        };
        for (key, context) in [
            ("rules", None),
            ("allow", Some(RuleDecision::Allow)),
            ("deny", Some(RuleDecision::Deny)),
            ("ask", Some(RuleDecision::Ask)),
        ] {
            let Some(value) = object.get(key) else {
                continue;
            };
            let key_path = format!("permissions.{key}");
            let Some(list) = value.as_array() else {
                let outcome = invalid_rule_entry(
                    &setting_rule_raw(value),
                    &key_path,
                    context,
                    None,
                    "权限规则列表必须是数组",
                );
                record(outcome, key_path);
                continue;
            };
            for (index, entry) in list.iter().enumerate() {
                let key_path = format!("{key_path}.{index}");
                let outcome = rule_from_settings_value_with_diagnostics(entry, context, &key_path);
                record(outcome, key_path);
            }
        }

        let boundary = boundary_settings(object, &mut parse_diagnostics);
        let off = mode_value.is_some_and(|raw| {
            matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "off" | "disabled" | "none" | "false" | "0"
            )
        });
        // `disableBypassPermissionsMode` 是 managed policy 的强制键：同层写下的
        // `mode: "off"` 不能把整层权限检查关掉，否则 managed deny/allow 规则与
        // bypass 降级全部失效。把 off 解释为 default（fail-closed），继续解析
        // 规则；`mode_value` 里的字符串无法 parse 时下面会落到 Default。
        if off && !settings_disable_bypass(value) {
            return Some(None);
        }
        let mode = match mode_value {
            Some(raw) => Some(PermissionMode::parse(raw).unwrap_or(PermissionMode::Default)),
            None => None,
        };
        // 规则、边界与额外目录只改变各自的配置，省略模式时仍使用工作区基线。
        let has_policy_settings = [
            "rules",
            "allow",
            "deny",
            "ask",
            "addDirs",
            "workspaceRoots",
            "additionalDirectories",
            "disableBypassPermissionsMode",
            "disable_bypass_permissions_mode",
            "blockReadsOutsideWorkingDirectories",
            "block_reads_outside_working_directories",
            "blockWritesOutsideWorkingDirectories",
            "block_writes_outside_working_directories",
            "denyInsteadOfPrompting",
            "deny_instead_of_prompting",
        ]
        .iter()
        .any(|key| object.contains_key(*key));
        if mode.is_none() && !has_policy_settings {
            return None;
        }
        let mode = mode.unwrap_or(PermissionMode::Workspace);
        let policy = PermissionPolicy {
            mode,
            workspace_roots: roots,
            rules,
        };
        let mut engine = Self::build(policy, parse_diagnostics, rule_keys);
        engine.block_reads_outside_workspace = boundary.block_reads_outside_workspace;
        engine.block_writes_outside_workspace = boundary.block_writes_outside_workspace;
        engine.deny_instead_of_prompting = boundary.deny_instead_of_prompting;
        Some(Some(engine))
    }

    fn with_flags_and_bypass(mut self, flags: &PermissionFlags, bypass_disabled: bool) -> Self {
        self.bypass_disabled = bypass_disabled;
        self.apply_flags(flags);
        self
    }

    fn apply_flags(&mut self, flags: &PermissionFlags) {
        {
            let mut policy = self
                .policy
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(mode) = flags.mode {
                policy.mode = self.allowed_mode(mode);
            }
            if self.bypass_disabled && policy.mode.is_bypass() {
                policy.mode = PermissionMode::Default;
            }
            let first_rule = if policy.workspace_roots.is_empty() && !flags.add_dirs.is_empty() {
                0
            } else {
                policy.rules.len()
            };
            let keys = self
                .rule_keys
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let parse_diagnostics = self
                .parse_diagnostics
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (specs, decision) in [
                (&flags.allow, RuleDecision::Allow),
                (&flags.deny, RuleDecision::Deny),
                (&flags.ask, RuleDecision::Ask),
            ] {
                for spec in specs {
                    let outcome = parse_text_rule(spec, decision, "");
                    if let Some(rule) = outcome.rule {
                        policy.rules.push(rule);
                        keys.push(None);
                    }
                    parse_diagnostics.extend(outcome.diagnostics);
                }
            }
            policy
                .workspace_roots
                .extend(flags.add_dirs.iter().cloned());
            self.normalize_updated_rules(&mut policy, first_rule);
        }
        // 规则变更后，之前按旧规则记住的会话批准不能继续生效。
        self.clear_session_allow();
    }

    /// 从 `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE` 构造。
    ///
    /// 未设置或 `off`/`disabled`/`none` 时返回 `None`（不启用权限检查）。
    /// 未知值按 `default` 处理，而不是静默放行。
    pub fn from_env(cwd: impl AsRef<std::path::Path>) -> Option<Self> {
        // 空值（`export KIANA_PERMISSIONS=`）按**未设置**处理，但不能遮蔽另一个变量：
        // `KIANA_PERMISSIONS="" KIANA_PERMISSION_MODE=read-only` 仍必须是 read-only。
        let mut selected = None;
        for name in ["KIANA_PERMISSIONS", "KIANA_PERMISSION_MODE"] {
            let Some(value) = std::env::var_os(name) else {
                continue;
            };
            if value.to_string_lossy().trim().is_empty() {
                continue;
            }
            selected = Some(value);
            break;
        }
        let raw = selected?;
        let raw = match raw.into_string() {
            Ok(value) => value,
            // 非 UTF-8 不能当成「未设置」——那会静默关闭整层权限检查。按 `default`
            // 处理（与未知值一致），保持 fail-closed。
            Err(_) => {
                return Some(Self::new(PermissionPolicy::new(
                    PermissionMode::Default,
                    cwd.as_ref(),
                )));
            }
        };
        let raw = raw.trim().to_ascii_lowercase();
        if matches!(raw.as_str(), "off" | "disabled" | "none" | "false" | "0") {
            return None;
        }
        let mode = PermissionMode::parse(&raw).unwrap_or(PermissionMode::Default);
        Some(Self::new(PermissionPolicy::new(mode, cwd.as_ref())))
    }

    /// 当前策略的克隆。
    ///
    /// 返回克隆而不是引用，是因为策略可以在运行期被
    /// [`PermissionEngine::set_mode`] / [`PermissionEngine::set_rules`] 修改。
    pub fn policy(&self) -> PermissionPolicy {
        self.policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 更新只读模式的 bash 策略，保留现有权限规则与工作区根。
    pub fn set_read_only_shell_config(&self, config: ReadOnlyShellConfig) {
        *self
            .read_only_shell
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
    }

    /// 返回解析及 glob 编译诊断，顺序稳定，读取后仍然保留。
    pub fn rule_diagnostics(&self) -> Vec<RuleDiagnostic> {
        let mut diagnostics = self
            .parse_diagnostics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        diagnostics.extend(
            self.glob_diagnostics
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .cloned(),
        );
        diagnostics
    }

    /// 当前模式。
    pub fn mode(&self) -> PermissionMode {
        self.policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mode
    }

    /// 运行期切换模式。
    ///
    /// 模式变更会清空本会话的「总是允许」记录：旧模式下的批准不应该在新模式下继续
    /// 生效，否则切到 `read-only` 后仍可能执行此前批准过的命令。
    pub fn set_mode(&self, mode: PermissionMode) {
        let mode = self.allowed_mode(mode);
        self.policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mode = mode;
        self.clear_session_allow();
    }

    /// managed policy 是否禁用了 `bypass` 模式。
    pub fn bypass_permissions_disabled(&self) -> bool {
        self.bypass_disabled
    }

    /// 本会话「总是允许」记录的数量（`/permissions` 面板只读展示）。
    pub fn session_allow_count(&self) -> usize {
        self.session_allow
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// 把 managed policy 禁止的模式降级（bypass → default）。
    fn allowed_mode(&self, mode: PermissionMode) -> PermissionMode {
        if self.bypass_disabled && mode.is_bypass() {
            PermissionMode::Default
        } else {
            mode
        }
    }

    fn normalize_updated_rules(&self, policy: &mut PermissionPolicy, first_rule: usize) {
        let keys = {
            let mut keys = self
                .rule_keys
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            keys.resize(policy.rules.len(), None);
            keys.clone()
        };
        // 先读取解析诊断快照，编译时只持有编译诊断的锁。
        let parse_diagnostics = self
            .parse_diagnostics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut diagnostics = self
            .glob_diagnostics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::normalize_rule_paths(
            policy,
            self.glob_home.as_deref(),
            &mut diagnostics,
            first_rule,
            &keys,
            &parse_diagnostics,
        );
    }

    /// 替换全部规则。
    pub fn set_rules(&self, rules: Vec<PermissionRule>) {
        let mut policy = self
            .policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        policy.rules = rules;
        self.rule_keys
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.parse_diagnostics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.normalize_updated_rules(&mut policy, 0);
        drop(policy);
        self.clear_session_allow();
    }

    /// 追加规则（不覆盖已有规则）。
    pub fn add_rules(&self, rules: impl IntoIterator<Item = PermissionRule>) {
        let mut policy = self
            .policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let first_rule = policy.rules.len();
        policy.rules.extend(rules);
        self.normalize_updated_rules(&mut policy, first_rule);
        drop(policy);
        self.clear_session_allow();
    }

    /// 追加一个可写工作区根。
    pub fn add_workspace_root(&self, root: impl Into<PathBuf>) {
        let mut policy = self
            .policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let base = policy.workspace_roots.first().map(PathBuf::as_path);
        let first_root = base.is_none();
        let root = crate::request::resolve_rule_path(base, &root.into());
        if !root.is_absolute() {
            return;
        }
        policy.workspace_roots.push(root);
        if first_root {
            self.normalize_updated_rules(&mut policy, 0);
            drop(policy);
            self.clear_session_allow();
        }
    }

    /// Remove revoked settings roots and clear approvals that used the previous workspace.
    pub fn remove_workspace_roots(&self, roots: &[PathBuf]) {
        let mut policy = self
            .policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cwd = policy.workspace_roots.first().cloned();
        policy
            .workspace_roots
            .retain(|path| Some(path) == cwd.as_ref() || !roots.contains(path));
        drop(policy);
        self.clear_session_allow();
    }

    /// 评估一次请求。
    ///
    /// `permissions.denyInsteadOfPrompting` 开启时，任何 `Ask` 都会在返回前改写成
    /// `Deny`：调用方没有可弹出的审批，`approval_can_persist` 也一并拒绝持久化。
    pub fn evaluate(&self, request: &PermissionRequest) -> PermissionDecision {
        self.enforce_prompt_policy(self.evaluate_with_boundaries(request))
    }

    /// 对调用方派生的决策应用 `denyInsteadOfPrompting`。
    pub fn enforce_prompt_policy(&self, decision: PermissionDecision) -> PermissionDecision {
        if !self.deny_instead_of_prompting {
            return decision;
        }
        match decision {
            PermissionDecision::Ask { reason, .. } => PermissionDecision::Deny {
                reason: format!(
                    "Permission denied: permissions.denyInsteadOfPrompting converts prompts into denials (the request would have asked: {reason})."
                ),
            },
            decision => decision,
        }
    }

    fn evaluate_with_boundaries(&self, request: &PermissionRequest) -> PermissionDecision {
        let policy = self
            .policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // managed policy 禁用 bypass 时，即使策略对象里是 bypass（例如直接构造的
        // `PermissionPolicy`），评估也按 default 处理。
        let mode = if self.bypass_disabled && policy.mode.is_bypass() {
            PermissionMode::Default
        } else {
            policy.mode
        };
        if !mode.is_bypass()
            && let Some(reason) =
                command::catastrophic_reason(request.command.as_deref().unwrap_or_default())
        {
            return PermissionDecision::Deny {
                reason: format!("Permission denied: command is blocked as destructive ({reason})."),
            };
        }

        if let Some(rule) = policy
            .rules
            .iter()
            .find(|rule| rule.decision() == RuleDecision::Deny && rule.matches(request))
        {
            return PermissionDecision::Deny {
                reason: rule.reason().map_or_else(
                    || {
                        format!(
                            "Permission denied by rule for tool '{}' ({}).",
                            request.tool_name,
                            request.action.as_str()
                        )
                    },
                    str::to_string,
                ),
            };
        }

        // 即使另有 Allow 或模式默认放行，损坏的域配置也必须先修正。
        if is_web_fetch_tool(&request.tool_name)
            && let Some(diagnostic) = self
                .parse_diagnostics
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .find(|diagnostic| diagnostic.code == "invalid-domain")
        {
            return PermissionDecision::Deny {
                reason: format!("Permission denied: {}", diagnostic.summary()),
            };
        }

        // virtual operations：`cat`/`ls`/`curl`/重定向被映射成 read_file /
        // list_directory / web_fetch / write_file。Deny/Ask 型 Tool 规则因此也能约束
        // shell 的等价操作；Allow 不参与（避免用读规则扩大 shell 权限）。
        if let Some(reason) = virtual_operation_rule(&policy, request, RuleDecision::Deny) {
            return PermissionDecision::Deny { reason };
        }

        // 边界键：显式拒绝与 Deny 规则同级，bypass 下也生效；先于会话批准与
        // `.git`/`.kiana` Ask，因此「总是允许」不能把它改回 Ask/Allow。
        if let Some(reason) = self.boundary_denial(&policy, request) {
            return PermissionDecision::Deny { reason };
        }

        // 只读模式的限制先于任何会话批准或 Allow 规则。通过门控的调用仍受 Ask 规则约束。
        let read_only = if mode == PermissionMode::ReadOnly {
            let config = self
                .read_only_shell
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let decision = read_only_decision(&policy, request, &config);
            // 其它工具的能力由宿主定义，保留显式授权和按来源隔离的审批语义。
            if request.action != ActionKind::Other
                && matches!(decision, PermissionDecision::Deny { .. })
            {
                return decision;
            }
            Some(decision)
        } else {
            None
        };

        // shell 写入 `.git`/`.kiana` 等于写入会在下一次 git 命令或启动时执行的代码。
        // 这条检查先于会话批准与 Allow 规则：即使用户写过 `Tool{bash,Allow}` 或
        // `PathPrefix{cwd,Allow}`，重定向到这些受保护目录也必须先确认。
        if matches!(request.action, ActionKind::Execute | ActionKind::Write)
            && !mode.is_bypass()
            && mode != PermissionMode::ReadOnly
            && request
                .paths
                .iter()
                .any(|path| is_protected_subpath(path, &policy.workspace_roots))
        {
            return PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "{} writes a protected subdirectory (.git/.kiana)",
                    request.action.as_str()
                ),
            };
        }

        // 用户显式「总是允许」生成的规则先于 Ask 规则与 shell 分析检查，但**晚于**
        // Deny/灾难性命令与 .git/.kiana 安全检查：后者每次都必须重新确认。没有这一步，
        // Local/Project 作用域的批准在命中 Ask 规则时会永远无效（每次仍然询问），
        // 只有 Session 作用域因为会话批准检查更早而表现不同。
        if let Some(rule) = policy.rules.iter().find(|rule| {
            rule.is_approved() && rule.decision() == RuleDecision::Allow && rule.matches(request)
        }) {
            return PermissionDecision::Allow {
                reason: rule.reason().map_or_else(
                    || {
                        format!(
                            "Previously approved for tool '{}' ({}).",
                            request.tool_name,
                            request.action.as_str()
                        )
                    },
                    str::to_string,
                ),
            };
        }

        if self.is_session_allowed(request) {
            return PermissionDecision::Allow {
                reason: format!(
                    "Previously approved for this session: {}",
                    request.approval_key()
                ),
            };
        }

        if let Some(rule) = policy
            .rules
            .iter()
            .find(|rule| rule.decision() == RuleDecision::Ask && rule.matches(request))
        {
            let mut prompt = request.approval_message();
            let reason = rule.reason().map_or_else(
                || {
                    format!(
                        "Ask rule matched for tool '{}' ({}).",
                        request.tool_name,
                        request.action.as_str()
                    )
                },
                str::to_string,
            );
            if let Some(rule_reason) = rule.reason() {
                prompt = format!("{rule_reason}\n\n{prompt}");
            }
            return PermissionDecision::Ask { prompt, reason };
        }

        if let Some(reason) = virtual_operation_rule(&policy, request, RuleDecision::Ask) {
            return PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason,
            };
        }

        // 解析失败/超限 → Unknown：不能因为“没匹配到 Deny/Ask”就按 Allow 规则放行。
        // 只读模式已完成逐段检查；bypass 是用户显式关闭全部检查。
        if request.action == ActionKind::Execute
            && !mode.is_bypass()
            && mode != PermissionMode::ReadOnly
            && request
                .shell
                .as_ref()
                .is_some_and(|shell| !shell.is_trustworthy())
        {
            let status = request
                .shell
                .as_ref()
                .map(|shell| shell.status.as_str())
                .unwrap_or("unknown");
            return PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "shell command analysis is {status}; refusing to apply allow rules until the command is reviewed"
                ),
            };
        }

        if let Some(rule) = policy.rules.iter().find(|rule| {
            rule.decision() == RuleDecision::Allow
                // 完整复合命令可通过上面的显式审批放行。普通精确 Allow 只适用简单命令。
                && (request.simple_command || !matches!(rule, PermissionRule::ExactCommand { .. }))
                && rule.matches(request)
        }) {
            return PermissionDecision::Allow {
                reason: rule.reason().map_or_else(
                    || {
                        format!(
                            "Allowed by rule for tool '{}' ({}).",
                            request.tool_name,
                            request.action.as_str()
                        )
                    },
                    str::to_string,
                ),
            };
        }

        read_only.unwrap_or_else(|| base_decision(&policy, mode, request))
    }

    fn boundary_denial(
        &self,
        policy: &PermissionPolicy,
        request: &PermissionRequest,
    ) -> Option<String> {
        let roots = &policy.workspace_roots;
        let incomplete = request.analysis_incomplete;
        let block_reads = self.block_reads_outside_workspace
            && match request.action {
                ActionKind::Read => {
                    incomplete || !paths_strictly_within_workspace(&request.paths, roots)
                }
                ActionKind::Execute => {
                    incomplete || !paths_within_workspace(&request.read_paths, roots)
                }
                _ => false,
            };
        let block_writes = self.block_writes_outside_workspace
            && match request.action {
                ActionKind::Write => incomplete || !request.paths_inside(roots),
                ActionKind::Execute => incomplete || !paths_within_workspace(&request.paths, roots),
                _ => false,
            };
        let (names, verb) = match (block_reads, block_writes) {
            (true, true) => (
                "permissions.blockReadsOutsideWorkingDirectories and permissions.blockWritesOutsideWorkingDirectories",
                "are",
            ),
            (true, false) => ("permissions.blockReadsOutsideWorkingDirectories", "is"),
            (false, true) => ("permissions.blockWritesOutsideWorkingDirectories", "is"),
            (false, false) => return None,
        };
        let detail = if incomplete {
            "the request analysis is incomplete, so its paths cannot be proven to stay inside the workspace"
        } else {
            "the request touches paths outside the workspace"
        };
        Some(format!(
            "Permission denied: {names} {verb} enabled and {detail}."
        ))
    }

    /// 记住“本会话允许”。
    pub fn record_session_allow(&self, request: &PermissionRequest) {
        self.session_allow
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(request.approval_key());
    }

    /// 清空本会话的批准记录。
    pub fn clear_session_allow(&self) {
        self.session_allow
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// 当前会话是否已批准该请求。
    pub fn is_session_allowed(&self, request: &PermissionRequest) -> bool {
        self.session_allow
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&request.approval_key())
    }

    /// 这次 `Ask` 是否允许用「总是允许」（任何作用域）记住。
    ///
    /// `.git`/`.kiana` 受保护目录的写入是安全确认：`evaluate` 先于会话批准与任何
    /// Allow/审批规则返回 `Ask`。这类确认必须每次重新询问，因此 UI 不应提供「总是
    /// 允许」，持久化入口也必须拒绝。其它 `Ask`（模式默认、显式 `Ask` 规则）可以由
    /// 用户显式批准覆盖。
    pub fn approval_can_persist(&self, request: &PermissionRequest) -> bool {
        // 所有 Ask 都已变成 Deny，没有可持久化的批准入口。
        if self.deny_instead_of_prompting {
            return false;
        }
        let policy = self
            .policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mode = if self.bypass_disabled && policy.mode.is_bypass() {
            PermissionMode::Default
        } else {
            policy.mode
        };
        if mode.is_bypass() || mode == PermissionMode::ReadOnly {
            // 这两种模式不会走到受保护目录的 Ask（bypass 全放行，read-only 直接拒绝）。
            return true;
        }
        !(matches!(request.action, ActionKind::Execute | ActionKind::Write)
            && request
                .paths
                .iter()
                .any(|path| is_protected_subpath(path, &policy.workspace_roots)))
    }
}

/// `permissions` 里的三个边界键。用命中的拼写定位诊断，并保持 camelCase 优先。
struct BoundarySettings {
    block_reads_outside_workspace: bool,
    block_writes_outside_workspace: bool,
    deny_instead_of_prompting: bool,
}

fn boundary_settings(
    object: &Map<String, Value>,
    diagnostics: &mut Vec<RuleDiagnostic>,
) -> BoundarySettings {
    BoundarySettings {
        block_reads_outside_workspace: boundary_flag(
            object,
            "blockReadsOutsideWorkingDirectories",
            "block_reads_outside_working_directories",
            diagnostics,
        ),
        block_writes_outside_workspace: boundary_flag(
            object,
            "blockWritesOutsideWorkingDirectories",
            "block_writes_outside_working_directories",
            diagnostics,
        ),
        deny_instead_of_prompting: boundary_flag(
            object,
            "denyInsteadOfPrompting",
            "deny_instead_of_prompting",
            diagnostics,
        ),
    }
}

fn boundary_flag(
    object: &Map<String, Value>,
    camel: &str,
    snake: &str,
    diagnostics: &mut Vec<RuleDiagnostic>,
) -> bool {
    let Some((key, value)) = [camel, snake]
        .into_iter()
        .find_map(|key| object.get(key).map(|value| (key, value)))
    else {
        return false;
    };
    match value {
        Value::Bool(value) => *value,
        Value::String(text) if text.eq_ignore_ascii_case("true") => true,
        Value::String(text) if text.eq_ignore_ascii_case("false") => false,
        _ => {
            // 按开启处理，避免配置错误静默放宽权限。
            diagnostics.push(synthesized_diagnostic(
                "invalid-boundary-value",
                "边界键必须是布尔值 true/false；非法值按开启处理（fail-closed）",
                RuleSeverity::Error,
                RuleDisposition::Dropped,
                &stringify_js_value(value),
                &format!("permissions.{key}"),
            ));
            true
        }
    }
}

/// `permissions.disableBypassPermissionsMode` / snake_case 别名是否为真。
///
/// 接受布尔 `true` 与 Claude Code 的字符串形态 `"disable"`（也接受 `"true"`）。
fn settings_disable_bypass(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    [
        "disableBypassPermissionsMode",
        "disable_bypass_permissions_mode",
    ]
    .iter()
    .find_map(|key| object.get(*key))
    .is_some_and(disable_flag_enabled)
}

fn disable_flag_enabled(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(value) => *value,
        serde_json::Value::String(text) => {
            text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("disable")
        }
        _ => false,
    }
}

/// 设备/标准流伪路径不参与工作区边界判定（`2>/dev/null` 是常见写法）。
fn is_neutral_io_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    matches!(
        text,
        "/dev/null"
            | "/dev/zero"
            | "/dev/stdin"
            | "/dev/stdout"
            | "/dev/stderr"
            | "/dev/fd/0"
            | "/dev/fd/1"
            | "/dev/fd/2"
    ) || text.starts_with("/proc/self/fd/")
}

/// 所有路径都在工作区内；空集合视为真（命令不显式触达路径）。
///
/// `/dev/null` 等中性路径只对 shell 执行豁免；文件读取必须先解析真实路径。
fn paths_within_workspace(paths: &[PathBuf], roots: &[PathBuf]) -> bool {
    paths
        .iter()
        .filter(|path| !is_neutral_io_path(path))
        .all(|path| path_is_inside(path, roots))
}

/// 严格版本：包含中性路径在内，所有路径都必须在工作区内（用于 Read 动作）。
fn paths_strictly_within_workspace(paths: &[PathBuf], roots: &[PathBuf]) -> bool {
    paths.iter().all(|path| path_is_inside(path, roots))
}

fn is_plan_session_tool(request: &PermissionRequest) -> bool {
    request.builtin
        && matches!(
            request.tool_name.as_str(),
            "update_plan" | "TodoWrite" | "EnterPlanMode" | "ExitPlanMode" | "AskUserQuestion"
        )
}

fn read_only_decision(
    policy: &PermissionPolicy,
    request: &PermissionRequest,
    config: &ReadOnlyShellConfig,
) -> PermissionDecision {
    match request.action {
        _ if is_plan_session_tool(request) => plan_session_tool_allowed(),
        ActionKind::Read => {
            if !request.analysis_incomplete
                && paths_strictly_within_workspace(&request.paths, &policy.workspace_roots)
                && paths_strictly_within_workspace(&request.read_paths, &policy.workspace_roots)
            {
                PermissionDecision::Allow {
                    reason: "read-only mode allows reads inside the workspace".to_string(),
                }
            } else {
                PermissionDecision::Deny {
                    reason: "read-only mode only allows reads inside the workspace; the target is outside or cannot be proven inside.".to_string(),
                }
            }
        }
        ActionKind::Execute if request.builtin && request.tool_name == "bash" => {
            match classify_read_only_shell(request.command.as_deref().unwrap_or_default(), config) {
                ReadOnlyShellDecision::Allow => PermissionDecision::Allow {
                    reason: "read-only shell policy allows the bash command".to_string(),
                },
                ReadOnlyShellDecision::Deny(reason) => PermissionDecision::Deny {
                    reason: format!("bash command is not read-only: {reason}"),
                },
            }
        }
        ActionKind::Network if matches!(request.tool_name.as_str(), "web_fetch" | "web_search") => {
            if request.builtin {
                return PermissionDecision::Allow {
                    reason: "read-only mode allows web queries".to_string(),
                };
            }
            // 同名扩展依然走既有网络审批，显式规则可以授权实际的查询工具。
            base_decision(policy, PermissionMode::Default, request)
        }
        action => PermissionDecision::Deny {
            reason: format!(
                "Permission mode 'read-only' does not allow {} actions (tool '{}').",
                action.as_str(),
                request.tool_name
            ),
        },
    }
}

fn plan_session_tool_allowed() -> PermissionDecision {
    PermissionDecision::Allow {
        reason: "permission mode allows built-in plan session tools".to_string(),
    }
}

fn base_decision(
    policy: &PermissionPolicy,
    mode: PermissionMode,
    request: &PermissionRequest,
) -> PermissionDecision {
    if is_plan_session_tool(request) {
        return plan_session_tool_allowed();
    }
    match mode {
        PermissionMode::ReadOnly => unreachable!("read-only permission mode is already handled"),
        PermissionMode::Workspace => match request.action {
            ActionKind::Read => {
                if !request.analysis_incomplete
                    && paths_strictly_within_workspace(&request.paths, &policy.workspace_roots)
                    && paths_strictly_within_workspace(&request.read_paths, &policy.workspace_roots)
                {
                    PermissionDecision::Allow {
                        reason: "read is inside the workspace".to_string(),
                    }
                } else {
                    let reason = if request.analysis_incomplete {
                        "read analysis is incomplete, so the target cannot be proven to be inside the workspace"
                    } else {
                        "read is outside the workspace"
                    };
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: reason.to_string(),
                    }
                }
            }
            ActionKind::Write => {
                if !request.analysis_incomplete
                    && request.paths_inside(&policy.workspace_roots)
                    && !request
                        .paths
                        .iter()
                        .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                {
                    PermissionDecision::Allow {
                        reason: "write is inside the workspace".to_string(),
                    }
                } else {
                    let reason = if request.analysis_incomplete {
                        "write analysis is incomplete, so the target cannot be proven to be inside the workspace"
                    } else if request
                        .paths
                        .iter()
                        .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                    {
                        "write targets a protected subdirectory (.git/.kiana)"
                    } else {
                        "write is outside the workspace"
                    };
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: reason.to_string(),
                    }
                }
            }
            ActionKind::Execute => {
                let untrustworthy = request.analysis_incomplete
                    || request
                        .shell
                        .as_ref()
                        .is_some_and(|shell| !shell.is_trustworthy())
                    || command::has_inline_interpreter_script(&request.command_tokens);
                if untrustworthy || request.is_dangerous() {
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: "shell command is dangerous or its analysis is incomplete; it cannot be proven to stay inside the workspace".to_string(),
                    }
                } else if request.network {
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: "command may access the network".to_string(),
                    }
                } else if !paths_within_workspace(&request.paths, &policy.workspace_roots)
                    || !paths_within_workspace(&request.read_paths, &policy.workspace_roots)
                {
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: "command reads or writes paths outside the workspace".to_string(),
                    }
                } else {
                    PermissionDecision::Allow {
                        reason: "command runs inside the workspace sandbox".to_string(),
                    }
                }
            }
            // SEC-01-02：内建非文件工具（task/skill 等）可以沿用放行语义；由扩展/
            // SDK 注册的工具不是内建能力，默认必须 Ask。它们可以执行宿主侧副作用
            // （部署、远程 API、网络访问），不能仅凭 workspace 模式免审。
            ActionKind::Other if request.builtin => PermissionDecision::Allow {
                reason: "workspace mode allows built-in non-filesystem tools".to_string(),
            },
            ActionKind::Other => PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "extension tool '{}' requires explicit approval in workspace mode",
                    request.tool_name
                ),
            },
            action => PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "workspace mode asks before {} actions (tool '{}').",
                    action.as_str(),
                    request.tool_name
                ),
            },
        },
        PermissionMode::Default => match request.action {
            ActionKind::Read => PermissionDecision::Allow {
                reason: "default mode allows reads".to_string(),
            },
            action => PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "default mode asks before {} actions (tool '{}').",
                    action.as_str(),
                    request.tool_name
                ),
            },
        },
        PermissionMode::AcceptEdits => match request.action {
            ActionKind::Read => PermissionDecision::Allow {
                reason: "accept-edits mode allows reads".to_string(),
            },
            ActionKind::Write => {
                // `.git` / `.kiana` 与沙箱的只读保护一致：写它们等于写入会在下一次
                // git 命令时执行的代码，不能因为“在工作区内”就自动放行。
                if !request.analysis_incomplete
                    && request.paths_inside(&policy.workspace_roots)
                    && !request
                        .paths
                        .iter()
                        .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                {
                    PermissionDecision::Allow {
                        reason: "write is inside the workspace".to_string(),
                    }
                } else {
                    let reason = if request.analysis_incomplete {
                        "write analysis is incomplete, so the target cannot be proven to be inside the workspace"
                    } else if request
                        .paths
                        .iter()
                        .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                    {
                        "write targets a protected subdirectory (.git/.kiana)"
                    } else {
                        "write is outside the workspace"
                    };
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: reason.to_string(),
                    }
                }
            }
            action => PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "accept-edits mode asks before {} actions (tool '{}').",
                    action.as_str(),
                    request.tool_name
                ),
            },
        },
        PermissionMode::BypassPermissions => PermissionDecision::Allow {
            reason: "bypass mode allows every call".to_string(),
        },
    }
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

fn rule_decision(value: Option<&serde_json::Value>) -> Option<RuleDecision> {
    match value?.as_str()?.trim().to_ascii_lowercase().as_str() {
        "allow" => Some(RuleDecision::Allow),
        "ask" => Some(RuleDecision::Ask),
        "deny" => Some(RuleDecision::Deny),
        _ => None,
    }
}

/// settings 规则里的可选 `actions` 列表（`["read","write"]` 等）。
///
/// 形状错误（不是数组）或没有可识别的动作时返回空列表：规则不作用于任何动作。
/// 不能退化成 `None`——那会让规则作用于全部动作，把作者写错的限制变成授权。
fn parse_rule_actions(value: Option<&serde_json::Value>) -> Option<Vec<ActionKind>> {
    let value = value?;
    let Some(items) = value.as_array() else {
        return Some(Vec::new());
    };
    Some(
        items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .filter_map(|raw| {
                serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
            })
            .collect::<Vec<ActionKind>>(),
    )
}

fn synthesized_diagnostic(
    code: &str,
    message: &str,
    severity: RuleSeverity,
    disposition: RuleDisposition,
    raw: &str,
    key_path: &str,
) -> RuleDiagnostic {
    RuleDiagnostic {
        code: code.to_owned(),
        message: message.to_owned(),
        severity,
        disposition,
        raw: raw.chars().take(RULE_DIAGNOSTIC_RAW_LIMIT).collect(),
        key_path: key_path.to_owned(),
    }
}

fn invalid_rule_severity(decision: Option<RuleDecision>) -> RuleSeverity {
    if decision == Some(RuleDecision::Allow) {
        RuleSeverity::Warning
    } else {
        RuleSeverity::Error
    }
}

fn recover_malformed_rule(
    raw: &str,
    key_path: &str,
    decision: Option<RuleDecision>,
    tool: Option<&str>,
    code: &str,
    message: &str,
) -> RuleParseOutcome {
    let (rule, disposition) = match (decision, tool) {
        (Some(decision @ (RuleDecision::Ask | RuleDecision::Deny)), Some(tool)) => (
            Some(PermissionRule::tool(tool, decision)),
            RuleDisposition::DowngradedToToolWide,
        ),
        (Some(decision @ (RuleDecision::Ask | RuleDecision::Deny)), None) => (
            Some(PermissionRule::tool("*", decision)),
            RuleDisposition::DowngradedToGlobal,
        ),
        (Some(RuleDecision::Allow) | None, _) => (None, RuleDisposition::Dropped),
    };
    RuleParseOutcome {
        rule,
        diagnostics: vec![synthesized_diagnostic(
            code,
            message,
            invalid_rule_severity(decision),
            disposition,
            raw,
            key_path,
        )],
    }
}

fn invalid_rule_entry(
    raw: &str,
    key_path: &str,
    decision: Option<RuleDecision>,
    tool: Option<&str>,
    message: &str,
) -> RuleParseOutcome {
    recover_malformed_rule(raw, key_path, decision, tool, "invalid-entry-type", message)
}

fn parse_text_rule(spec: &str, decision: RuleDecision, key_path: &str) -> RuleParseOutcome {
    let mut outcome = parse_policy_rule_spec(spec, decision);
    if outcome.rule.is_none() && outcome.diagnostics.is_empty() {
        return invalid_rule_entry(spec, key_path, Some(decision), None, "规则文本需要有效的值");
    }
    for diagnostic in &mut outcome.diagnostics {
        diagnostic.key_path = key_path.to_owned();
    }
    outcome
}

fn parse_policy_rule_spec(spec: &str, decision: RuleDecision) -> RuleParseOutcome {
    let text = spec.trim_start();
    let domain = if let Some((tool, content)) = text.split_once('(')
        && is_web_fetch_tool(tool)
        && let Some(pattern) = content.strip_prefix("domain:")
    {
        pattern
            .trim_end()
            .strip_suffix(')')
            .ok_or("域名规则需要完整的 WebFetch(domain:主机名) 括号")
    } else if let Some((prefix, pattern)) = text.split_once([':', '='])
        && prefix.eq_ignore_ascii_case("domain")
    {
        Ok(pattern)
    } else {
        return parse_rule_spec(spec, decision);
    };
    match domain.and_then(validate_domain_pattern) {
        Ok(host) => RuleParseOutcome {
            rule: Some(PermissionRule::Domain {
                host,
                decision,
                reason: None,
            }),
            diagnostics: Vec::new(),
        },
        Err(message) => recover_malformed_rule(
            spec,
            "",
            Some(decision),
            Some("web_fetch"),
            "invalid-domain",
            message,
        ),
    }
}

/// 供兼容性单测读取设置规则本身。
#[cfg(test)]
fn rule_from_settings_value(value: &Value) -> Option<PermissionRule> {
    rule_from_settings_value_with_diagnostics(value, None, "").rule
}

fn rule_from_settings_value_with_diagnostics(
    value: &Value,
    context: Option<RuleDecision>,
    key_path: &str,
) -> RuleParseOutcome {
    if let Some(spec) = value.as_str()
        && let Some(decision) = context
    {
        return parse_text_rule(spec, decision, key_path);
    }
    let Some(object) = value.as_object() else {
        return invalid_rule_entry(
            &setting_rule_raw(value),
            key_path,
            context,
            None,
            "权限规则条目的类型无效",
        );
    };
    if ![
        "argv", "glob", "domain", "tool", "command", "path", "pattern",
    ]
    .iter()
    .any(|key| object.contains_key(*key))
    {
        let mut outcome = invalid_rule_entry(
            &stringify_js_value(value),
            key_path,
            context,
            None,
            "权限规则对象缺少可识别的规则字段",
        );
        outcome.diagnostics[0].severity = RuleSeverity::Error;
        return outcome;
    }

    let scoped_domain = object.contains_key("domain") && object.contains_key("tool");
    let declared = rule_decision(object.get("decision"));
    let Some(decision) = context.or(declared) else {
        return recover_malformed_rule(
            &stringify_js_value(value),
            key_path,
            None,
            None,
            if scoped_domain {
                "invalid-domain"
            } else {
                "invalid-rule-decision"
            },
            "规则对象需要有效的 decision",
        );
    };
    let rule = match settings_rule_shape(object, decision) {
        Ok(rule) => rule,
        Err(InvalidRuleShape::EntryType { tool, message }) => {
            if let Some(tool) = tool {
                return invalid_rule_entry(
                    &stringify_js_value(value),
                    key_path,
                    Some(decision),
                    Some(tool),
                    message,
                );
            }
            return RuleParseOutcome {
                rule: None,
                diagnostics: vec![synthesized_diagnostic(
                    "invalid-entry-type",
                    message,
                    invalid_rule_severity(Some(decision)),
                    RuleDisposition::Dropped,
                    &stringify_js_value(value),
                    key_path,
                )],
            };
        }
        Err(InvalidRuleShape::Domain { code, message }) => {
            return recover_malformed_rule(
                &stringify_js_value(value),
                key_path,
                Some(decision),
                Some("web_fetch"),
                code,
                message,
            );
        }
        Err(InvalidRuleShape::Glob {
            source,
            actions,
            message,
        }) => {
            let (rule, disposition) = if decision == RuleDecision::Allow {
                (None, RuleDisposition::Dropped)
            } else {
                (
                    Some(PermissionRule::PathGlob {
                        pattern: PathGlobPattern::unparsed(source.to_owned(), actions),
                        decision,
                        reason: None,
                    }),
                    RuleDisposition::DowngradedToToolWide,
                )
            };
            return RuleParseOutcome {
                rule,
                diagnostics: vec![synthesized_diagnostic(
                    "invalid-glob",
                    &message,
                    invalid_rule_severity(Some(decision)),
                    disposition,
                    &stringify_js_value(value),
                    key_path,
                )],
            };
        }
    };
    let conflicting_decision =
        declared != Some(decision) && (!scoped_domain || object.contains_key("decision"));
    let diagnostics = if context.is_some() && conflicting_decision {
        let severity = match (declared, decision) {
            (Some(RuleDecision::Allow), RuleDecision::Ask | RuleDecision::Deny)
            | (Some(RuleDecision::Ask), RuleDecision::Deny) => RuleSeverity::Error,
            _ => RuleSeverity::Warning,
        };
        // 处置针对对象中无效或冲突的 decision，规则继续采用数组决策。
        vec![synthesized_diagnostic(
            "invalid-rule-decision",
            &format!(
                "规则对象的 decision 缺失、无效或冲突，已采用数组决策 {}",
                decision.as_str()
            ),
            severity,
            RuleDisposition::Dropped,
            &stringify_js_value(value),
            key_path,
        )]
    } else {
        Vec::new()
    };
    RuleParseOutcome {
        rule: Some(rule),
        diagnostics,
    }
}

fn setting_rule_raw(value: &Value) -> std::borrow::Cow<'_, str> {
    match value.as_str() {
        Some(text) => std::borrow::Cow::Borrowed(text),
        None => std::borrow::Cow::Owned(stringify_js_value(value)),
    }
}

enum InvalidRuleShape<'a> {
    EntryType {
        tool: Option<&'a str>,
        message: &'static str,
    },
    Glob {
        source: &'a str,
        actions: Vec<ActionKind>,
        message: String,
    },
    Domain {
        code: &'static str,
        message: &'static str,
    },
}

fn settings_rule_shape(
    object: &Map<String, Value>,
    decision: RuleDecision,
) -> Result<PermissionRule, InvalidRuleShape<'_>> {
    let tool = object
        .get("tool")
        .and_then(Value::as_str)
        .filter(|tool| !tool.trim().is_empty());
    let invalid_entry = |message| InvalidRuleShape::EntryType { tool, message };
    if object.contains_key("tool") && tool.is_none() && !object.contains_key("domain") {
        return Err(invalid_entry("tool 需要非空字符串"));
    }
    let rule = if let Some(argv) = object.get("argv") {
        // argv 优先于 command，保留精确匹配语义。
        let invalid_argv = || invalid_entry("argv 需要由非空字符串组成的非空数组");
        let argv = argv
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(invalid_argv)?;
        if argv.is_empty() || argv.iter().any(String::is_empty) {
            return Err(invalid_argv());
        }
        PermissionRule::exact_argv(argv, decision)
    } else if let Some(glob) = object.get("glob") {
        let source = glob
            .as_str()
            .ok_or_else(|| invalid_entry("glob 需要字符串"))?;
        let actions = object
            .get("actions")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .map(|action| serde_json::from_value(action.clone()).ok())
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| invalid_entry("glob 需要有效的 actions 数组"))?;
        let pattern =
            parse_glob(source, actions.clone()).map_err(|diagnostic| InvalidRuleShape::Glob {
                source,
                actions,
                message: diagnostic.message,
            })?;
        PermissionRule::PathGlob {
            pattern,
            decision,
            reason: None,
        }
    } else if let Some(host) = object.get("domain") {
        let invalid_domain = |message| InvalidRuleShape::Domain {
            code: "invalid-domain",
            message,
        };
        let host = if object.contains_key("tool") {
            if !tool.is_some_and(is_web_fetch_tool) {
                return Err(invalid_domain("域名规则的 tool 必须是 web_fetch"));
            }
            validate_domain_pattern(
                host.as_str()
                    .ok_or_else(|| invalid_domain("domain 需要字符串"))?,
            )
            .map_err(invalid_domain)?
        } else {
            let host = host
                .as_str()
                .ok_or_else(|| invalid_entry("domain 需要字符串"))?;
            // 保留 WP04 无 tool 对象的精确域语义。通配规则落盘时显式写入 tool。
            if host.starts_with("*.") && validate_domain_pattern(host).is_ok() {
                return Err(InvalidRuleShape::Domain {
                    code: "unsupported-domain-pattern",
                    message: "域名通配规则需要显式声明 tool 为 web_fetch",
                });
            }
            normalize_domain_host(host).map_err(|error| invalid_domain(error.message()))?
        };
        PermissionRule::Domain {
            host,
            decision,
            reason: None,
        }
    } else if let Some(tool) = tool {
        PermissionRule::tool(tool, decision)
    } else if let Some(command) = object.get("command") {
        settings_command_rule(object, command, decision).ok_or(InvalidRuleShape::EntryType {
            tool: Some("bash"),
            message: "command 需要非空命令文本或字符串数组",
        })?
    } else if let Some(path) = object.get("path") {
        let path = path
            .as_str()
            .filter(|path| !path.trim().is_empty())
            .ok_or_else(|| invalid_entry("path 需要非空字符串"))?;
        PermissionRule::PathPrefix {
            prefix: PathBuf::from(path),
            actions: parse_rule_actions(object.get("actions")),
            decision,
            reason: None,
        }
    } else {
        let pattern = object
            .get("pattern")
            .and_then(Value::as_str)
            .filter(|pattern| !pattern.trim().is_empty())
            .ok_or_else(|| invalid_entry("pattern 需要非空字符串"))?;
        PermissionRule::tool(pattern, decision)
    };
    let rule = match object.get("reason").and_then(Value::as_str) {
        Some(reason) => rule.with_reason(reason),
        None => rule,
    };
    if object.get("approved").and_then(Value::as_bool) == Some(true) {
        let builtin = match object.get("origin").and_then(Value::as_str) {
            Some("builtin") => true,
            Some("custom") => false,
            _ => return Err(invalid_entry("approved 需要有效的 origin")),
        };
        return Ok(PermissionRule::Approved {
            rule: Box::new(rule),
            builtin,
        });
    }
    Ok(rule)
}

fn settings_command_rule(
    object: &Map<String, Value>,
    command: &Value,
    decision: RuleDecision,
) -> Option<PermissionRule> {
    let words = match command {
        Value::String(text) => text.split_whitespace().collect::<Vec<_>>(),
        Value::Array(items) => items
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    let text = command
        .as_str()
        .map_or_else(|| words.join(" "), str::to_owned);
    if text.trim().is_empty() {
        return None;
    }
    let rule = if object.get("exact").and_then(Value::as_bool) == Some(true) {
        PermissionRule::exact_command(text, decision)
    } else if object.get("wildcard").and_then(Value::as_bool) == Some(true) {
        PermissionRule::wildcard_command(text, decision)
    } else {
        PermissionRule::command(words.into_iter().map(str::to_owned).collect(), decision)
    };
    Some(rule)
}

/// 路径是否落在工作区里的受保护子目录（`.git` / `.kiana`）。
///
/// 必须按 canonical 路径判断：工作区里的 `link -> .git` 会让词法前缀看起来是 `link`，
/// 实际写入却落在 `.git` 里。
fn is_protected_subpath(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(resolved) = crate::request::canonical_with_missing(path) else {
        // 无法解析（链接环等）：按受保护处理，交给用户确认。
        return true;
    };
    roots.iter().any(|root| {
        let root = crate::request::canonical_with_missing(root)
            .unwrap_or_else(|| crate::request::normalize_path(root));
        let Ok(relative) = resolved.strip_prefix(&root) else {
            return false;
        };
        matches!(
            relative.components().next(),
            Some(Component::Normal(name)) if is_protected_name(name)
        )
    })
}

fn is_protected_name(name: &std::ffi::OsStr) -> bool {
    kiana_sandbox::DEFAULT_PROTECTED_SUBDIR_NAMES
        .iter()
        .any(|protected| {
            #[cfg(windows)]
            {
                name.to_string_lossy().eq_ignore_ascii_case(protected)
            }
            #[cfg(not(windows))]
            {
                name == std::ffi::OsStr::new(protected)
            }
        })
}

fn tool_matches(pattern: &str, name: &str) -> bool {
    if pattern == "*" || pattern == name {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return name.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix('*') {
        return name.ends_with(suffix);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::{ApprovalDecision, ApprovalScope};

    #[test]
    fn tool_patterns_match_end_wildcards() {
        assert!(tool_matches("*", "bash"));
        assert!(tool_matches("mcp__*", "mcp__docs__search"));
        assert!(tool_matches("*__search", "mcp__docs__search"));
        assert!(tool_matches("bash", "bash"));
        assert!(!tool_matches("bash", "bash2"));
    }

    #[test]
    fn command_prefix_requires_simple_command() {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "git status; rm -rf /"}),
            "/workspace",
        );
        let rule = PermissionRule::command(
            vec!["git".to_string(), "status".to_string()],
            RuleDecision::Allow,
        );
        assert!(!rule.matches(&request));
    }

    #[test]
    fn allow_prefix_rule_requires_exact_relative_command_paths() {
        let allow = PermissionRule::command(
            vec!["git".to_string(), "status".to_string()],
            RuleDecision::Allow,
        );
        for command in ["./git status", "sub/git status"] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({ "command": command }),
                "/workspace",
            );
            assert!(!allow.matches(&request), "{command} 不应命中 git 规则");
        }
        for command in ["git status", "/usr/bin/git status"] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({ "command": command }),
                "/workspace",
            );
            assert!(allow.matches(&request), "{command} 应命中 git 规则");
        }
        // 不受信任目录里的同名程序不能借用 Allow 规则。
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": "/tmp/evil/git status" }),
            "/workspace",
        );
        assert!(!allow.matches(&request));
    }

    #[test]
    fn command_prefix_sees_through_wrappers_and_absolute_paths() {
        let ask = PermissionRule::command(vec!["rm".to_string()], RuleDecision::Ask);
        for command in [
            "sudo rm -rf ~/Documents",
            "/bin/rm -rf ~/Documents",
            "env rm -rf ~/Documents",
            "timeout 5 rm -rf ~/Documents",
        ] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({ "command": command }),
                "/workspace",
            );
            assert!(ask.matches(&request), "{command} 应命中 rm 规则");
        }
    }

    #[test]
    fn ask_prefix_rule_applies_to_compound_commands() {
        let ask = PermissionRule::command(vec!["rm".to_string()], RuleDecision::Ask);
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi; rm -rf ~/Documents"}),
            "/workspace",
        );
        assert!(!request.simple_command);
        assert!(ask.matches(&request), "复合命令里的 rm 仍应触发 Ask 规则");
    }

    #[test]
    fn ask_prefix_rule_sees_shell_c_and_substitutions() {
        let ask = PermissionRule::command(vec!["rm".to_string()], RuleDecision::Ask);
        for command in [
            r#"bash -c "rm -rf ~/Documents""#,
            r#"sh -c 'rm -rf ~/Documents'"#,
            "echo $(rm -rf ~/Documents)",
            "echo `rm -rf ~/Documents`",
        ] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({ "command": command }),
                "/workspace",
            );
            assert!(ask.matches(&request), "{command} 应命中 rm 规则");
        }
    }

    #[test]
    fn allow_prefix_rule_does_not_match_privileged_variants() {
        let allow = PermissionRule::command(
            vec!["npm".to_string(), "test".to_string()],
            RuleDecision::Allow,
        );
        let plain = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "npm test"}),
            "/workspace",
        );
        assert!(allow.matches(&plain));

        for command in ["sudo npm test", "env npm test"] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({ "command": command }),
                "/workspace",
            );
            assert!(
                !allow.matches(&request),
                "{command} 不应命中未提权的 Allow 规则"
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn command_name_match_is_case_sensitive_on_unix() {
        let allow = PermissionRule::command(
            vec!["git".to_string(), "status".to_string()],
            RuleDecision::Allow,
        );
        for command in ["./GIT status", "./Git status"] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({ "command": command }),
                "/workspace",
            );
            assert!(
                !allow.matches(&request),
                "Unix 上的命令名区分大小写：{command}"
            );
        }
    }

    #[test]
    fn deny_prefix_rule_matches_the_wrapper_itself() {
        let deny = PermissionRule::command(vec!["sudo".to_string()], RuleDecision::Deny);
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "sudo rm -rf /tmp/foo"}),
            "/workspace",
        );
        assert!(deny.matches(&request));
    }

    #[test]
    fn allow_path_rule_rejects_incomplete_analysis() {
        let mut command = "echo x > /root/.bashrc".to_string();
        for _ in 0..40 {
            command = format!("echo $({command})");
        }
        let command = format!("touch /workspace/ok && {command}");
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(request.analysis_incomplete);
        let rule = PermissionRule::path("/workspace", RuleDecision::Allow);
        assert!(
            !rule.matches(&request),
            "分析不完整时路径集合不可信，Allow 规则必须失效"
        );
    }

    #[test]
    fn accept_edits_asks_before_writing_protected_subpaths() {
        let engine = PermissionEngine::new(PermissionPolicy::new(
            PermissionMode::AcceptEdits,
            "/workspace",
        ));
        for path in [".git/hooks/pre-commit", ".kiana/settings.json"] {
            let request = PermissionRequest::from_tool_call(
                "write",
                &serde_json::json!({ "path": format!("/workspace/{path}") }),
                "/workspace",
            );
            assert!(
                engine.evaluate(&request).is_ask(),
                "{path} 不能被 accept-edits 自动放行"
            );
        }
        let normal = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/workspace/src/lib.rs" }),
            "/workspace",
        );
        assert!(engine.evaluate(&normal).is_allow());
    }

    #[cfg(unix)]
    #[test]
    fn accept_edits_protected_subpath_via_symlink() {
        let workspace = tempfile::TempDir::new().expect("workspace");
        std::fs::create_dir_all(workspace.path().join(".git/hooks")).expect("git dir");
        std::os::unix::fs::symlink(".git", workspace.path().join("link")).expect("symlink");

        let engine = PermissionEngine::new(PermissionPolicy::new(
            PermissionMode::AcceptEdits,
            workspace.path().to_path_buf(),
        ));
        let request = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": workspace.path().join("link/hooks/pre-commit").to_string_lossy() }),
            workspace.path().to_path_buf(),
        );
        assert!(
            engine.evaluate(&request).is_ask(),
            "指向 .git 的符号链接不能被 accept-edits 自动放行"
        );
    }

    #[cfg(unix)]
    #[test]
    fn empty_path_prefix_is_rejected_and_never_matches_everything() {
        assert!(parse_cli_rule("path:", RuleDecision::Allow).is_none());
        assert!(parse_cli_rule("path:   ", RuleDecision::Deny).is_none());
        let rule = PermissionRule::PathPrefix {
            prefix: PathBuf::new(),
            actions: None,
            decision: RuleDecision::Allow,
            reason: None,
        };
        let request = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/etc/passwd" }),
            "/workspace",
        );
        assert!(!rule.matches(&request), "空前缀的 Allow 不能匹配一切");
    }

    #[test]
    fn tilde_path_rules_are_expanded_against_the_workspace_root() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let engine =
            PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, "/workspace"));
        let rule = parse_cli_rule("path:~/secrets", RuleDecision::Deny).expect("rule");
        engine.add_rules([rule]);
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({
                "command": format!("cat {}/secrets/key", home.display())
            }),
            "/workspace",
        );
        assert!(
            engine.evaluate(&request).is_deny(),
            "`~` 规则必须按 HOME 展开后匹配读取路径"
        );
    }

    #[test]
    fn configuration_disables_only_recognizes_explicit_off() {
        assert!(PermissionEngine::configuration_disables(
            "/workspace",
            Some(&serde_json::json!({"mode": "off"}))
        ));
        assert!(!PermissionEngine::configuration_disables(
            "/workspace",
            Some(&serde_json::json!({"mode": "read-only"}))
        ));
        assert!(!PermissionEngine::configuration_disables(
            "/workspace",
            Some(&serde_json::json!({"rules": []}))
        ));
    }

    #[test]
    fn approval_path_rule_is_scoped_to_the_approved_action() {
        let rule = PermissionRule::PathPrefix {
            prefix: PathBuf::from("/workspace"),
            actions: Some(vec![ActionKind::Write]),
            decision: RuleDecision::Allow,
            reason: None,
        };
        let write = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/workspace/notes.txt" }),
            "/workspace",
        );
        assert!(rule.matches(&write), "审批时的动作必须命中");
        let shell = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": "cat /workspace/notes.txt" }),
            "/workspace",
        );
        assert!(
            !rule.matches(&shell),
            "单文件写审批不能变成 shell 对该路径的通行证"
        );
    }

    #[test]
    fn malformed_rule_actions_do_not_widen_the_rule() {
        let rule = rule_from_settings_value(&serde_json::json!({
            "path": "/workspace",
            "decision": "allow",
            "actions": "write"
        }))
        .expect("rule parses");
        let write = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/workspace/notes.txt" }),
            "/workspace",
        );
        assert!(
            !rule.matches(&write),
            "无法识别的 actions 必须让规则不匹配任何动作，而不是匹配全部"
        );
    }

    #[test]
    fn write_allow_rules_cannot_bypass_the_protected_subdirectory_guard() {
        let engine = PermissionEngine::new(PermissionPolicy {
            mode: PermissionMode::Default,
            workspace_roots: vec![PathBuf::from("/workspace")],
            rules: vec![PermissionRule::tool("write", RuleDecision::Allow)],
        });
        let protected = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/workspace/.git/hooks/pre-commit" }),
            "/workspace",
        );
        assert!(
            engine.evaluate(&protected).is_ask(),
            "Allow 规则不能放行 .git/.kiana 的写入"
        );
        let normal = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/workspace/src/lib.rs" }),
            "/workspace",
        );
        assert!(engine.evaluate(&normal).is_allow());
    }

    #[test]
    fn malformed_permissions_object_does_not_disable_the_engine() {
        let malformed = serde_json::json!(5);
        assert!(
            !PermissionEngine::configuration_disables("/workspace", Some(&malformed)),
            "形状错误不能被当成 mode: off"
        );
        let engine = PermissionEngine::from_settings_and_flags(
            "/workspace",
            Some(&malformed),
            &PermissionFlags::default(),
        )
        .expect("engine should stay enabled");
        let write = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": "/workspace/notes.txt" }),
            "/workspace",
        );
        assert!(engine.evaluate(&write).is_ask(), "default 模式必须逐次批准");
    }

    #[test]
    fn cli_path_rules_with_spaces_stay_paths() {
        for spec in [
            r"C:\Users\me\Private Files",
            "/opt/My Apps",
            "./build cache",
            ".git",
            r"\\server\share\dir name",
        ] {
            let rule = parse_cli_rule(spec, RuleDecision::Deny).expect("rule parses");
            assert!(
                matches!(rule, PermissionRule::PathPrefix { .. }),
                "{spec} 必须是 PathPrefix"
            );
        }
        // 普通命令仍然按前缀规则处理。
        let rule = parse_cli_rule("git status", RuleDecision::Deny).expect("rule parses");
        assert!(matches!(rule, PermissionRule::CommandPrefix { .. }));
    }

    #[test]
    fn deny_path_rule_resolves_symlink_targets() {
        let workspace = tempfile::TempDir::new().expect("workspace");
        let secret = tempfile::TempDir::new().expect("secret");
        let link = workspace.path().join("link");
        std::os::unix::fs::symlink(secret.path(), &link).expect("symlink");
        std::fs::write(secret.path().join("shadow"), "secret").expect("write");

        let deny = PermissionRule::path(secret.path(), RuleDecision::Deny);
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": format!("cat {}/shadow", link.display()) }),
            workspace.path(),
        );
        assert!(deny.matches(&request), "符号链接指向 Deny 目录必须命中");
    }

    #[test]
    fn deny_path_rule_sees_read_and_incomplete_analysis() {
        let deny = PermissionRule::path("/etc", RuleDecision::Deny);
        let read = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "cat /etc/shadow"}),
            "/workspace",
        );
        assert!(deny.matches(&read), "读取路径也要命中 Deny");

        // `cd` 之后的相对写入无法按会话 cwd 解析：分析不完整时 Deny 必须命中。
        let changed_directory = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "cd /etc && echo key >> shadow"}),
            "/workspace",
        );
        assert!(deny.matches(&changed_directory));
    }

    #[test]
    fn allow_path_rule_ignores_read_only_paths() {
        let allow = PermissionRule::path("/workspace", RuleDecision::Allow);
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "touch /workspace/ok && cat /etc/shadow"}),
            "/workspace",
        );
        assert!(
            allow.matches(&request),
            "读取区外文件不应阻止工作区写入的 Allow"
        );
    }

    #[test]
    fn allow_path_rule_requires_every_path_inside() {
        let rule = PermissionRule::path("/workspace", RuleDecision::Allow);
        let inside = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "touch /workspace/ok"}),
            "/workspace",
        );
        assert!(rule.matches(&inside));

        let mixed = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "touch /workspace/ok && echo x > /root/.bashrc"}),
            "/workspace",
        );
        assert!(
            !rule.matches(&mixed),
            "Allow 路径规则不能在存在外部写入路径时整条放行"
        );
    }

    #[test]
    fn settings_mode_controls_base_decision() {
        let cwd = std::env::temp_dir();
        let write = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({"path": cwd.join("a.txt")}),
            &cwd,
        );
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&serde_json::json!({"mode": "read-only"})),
            &PermissionFlags::default(),
        )
        .expect("settings enable the engine");
        assert!(engine.evaluate(&write).is_deny());

        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&serde_json::json!({"mode": "accept-edits"})),
            &PermissionFlags::default(),
        )
        .expect("settings enable the engine");
        assert!(engine.evaluate(&write).is_allow());
    }

    #[test]
    fn settings_without_mode_keep_workspace_baseline() {
        let cwd = tempfile::tempdir().expect("workspace");
        let settings = serde_json::json!({"permissions": {"deny": ["Bash(rm:*)"]}});
        let engine = PermissionEngine::from_settings_and_flags(
            cwd.path(),
            settings.get("permissions"),
            &PermissionFlags::default(),
        )
        .expect("permission rules enable the engine");
        assert_eq!(engine.mode(), PermissionMode::Workspace);
        let request = |command| {
            PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({"command": command}),
                cwd.path(),
            )
        };
        assert!(engine.evaluate(&request("echo hi")).is_allow());
        assert!(engine.evaluate(&request("rm sample.txt")).is_deny());

        let explicit_default = serde_json::json!({
            "mode": "default",
            "deny": ["Bash(rm:*)"],
        });
        let engine = PermissionEngine::from_settings_and_flags(
            cwd.path(),
            Some(&explicit_default),
            &PermissionFlags::default(),
        )
        .expect("explicit default mode enables the engine");
        assert_eq!(engine.mode(), PermissionMode::Default);
        assert!(engine.evaluate(&request("echo hi")).is_ask());
    }

    #[test]
    fn settings_off_disables_the_engine_unless_a_flag_sets_a_mode() {
        let cwd = std::env::temp_dir();
        let settings = serde_json::json!({"mode": "off"});
        assert!(
            PermissionEngine::from_settings_and_flags(
                &cwd,
                Some(&settings),
                &PermissionFlags::default()
            )
            .is_none()
        );
        let flags = PermissionFlags {
            mode: Some(PermissionMode::BypassPermissions),
            ..Default::default()
        };
        let engine = PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags)
            .expect("an explicit CLI mode overrides settings off");
        assert_eq!(engine.mode(), PermissionMode::BypassPermissions);
    }

    #[test]
    fn managed_bypass_disable_prevents_off_from_disabling_the_engine() {
        let cwd = std::env::temp_dir();
        // managed policy 把 `disableBypassPermissionsMode` 合并进有效 permissions 后，
        // 用户/项目层写 `mode: "off"` 不能把整层权限检查关掉。
        let settings = serde_json::json!({
            "mode": "off",
            "disableBypassPermissionsMode": true,
            "rules": [{"tool": "bash", "decision": "deny"}]
        });
        assert!(
            !PermissionEngine::configuration_disables(&cwd, Some(&settings)),
            "managed policy must keep permissions enabled"
        );
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("managed policy must keep the engine alive");
        assert!(engine.bypass_permissions_disabled());
        assert_eq!(engine.mode(), PermissionMode::Default);

        // managed deny 规则仍然生效。
        let bash = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        assert!(engine.evaluate(&bash).is_deny(), "managed deny must apply");

        // 同层没有规则覆盖的写操作仍然逐次询问（不是静默放行）。
        let write = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({"path": cwd.join("notes.txt").to_string_lossy()}),
            &cwd,
        );
        assert!(engine.evaluate(&write).is_ask(), "default mode must ask");

        // 命令行 `--permission-mode bypass` 也被 managed 键降级，而不是重新启用 off。
        let flags = PermissionFlags {
            mode: Some(PermissionMode::BypassPermissions),
            ..Default::default()
        };
        let engine = PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags)
            .expect("engine");
        assert_eq!(engine.mode(), PermissionMode::Default);
        assert!(engine.evaluate(&bash).is_deny());

        // snake_case 与字符串形态同样触发保护。
        let snake = serde_json::json!({
            "mode": "disabled",
            "disable_bypass_permissions_mode": "disable",
        });
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&snake),
            &PermissionFlags::default(),
        )
        .expect("snake_case managed flag must keep the engine alive");
        assert!(engine.bypass_permissions_disabled());
        assert_eq!(engine.mode(), PermissionMode::Default);
    }

    #[test]
    fn managed_policy_disables_bypass_mode() {
        let cwd = std::env::temp_dir();
        let bash = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        // settings 里的 bypass 被 `disableBypassPermissionsMode` 降级为 default。
        let settings = serde_json::json!({
            "mode": "bypass",
            "disableBypassPermissionsMode": true
        });
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("engine");
        assert!(engine.bypass_permissions_disabled());
        assert_eq!(engine.mode(), PermissionMode::Default);
        assert!(engine.evaluate(&bash).is_ask());

        // 命令行 `--permission-mode bypass` 同样不能覆盖 managed policy。
        let flags = PermissionFlags {
            mode: Some(PermissionMode::BypassPermissions),
            ..Default::default()
        };
        let engine = PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags)
            .expect("engine");
        assert_eq!(engine.mode(), PermissionMode::Default);
        assert!(engine.evaluate(&bash).is_ask());

        // 运行期切换也被忽略。
        engine.set_mode(PermissionMode::BypassPermissions);
        assert_eq!(engine.mode(), PermissionMode::Default);
        assert!(engine.evaluate(&bash).is_ask());
    }

    #[test]
    fn bypass_disable_accepts_snake_case_and_string_form() {
        let cwd = std::env::temp_dir();
        let settings = serde_json::json!({
            "mode": "bypass",
            "disable_bypass_permissions_mode": "disable"
        });
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("engine");
        assert_eq!(engine.mode(), PermissionMode::Default);
        assert!(engine.bypass_permissions_disabled());
    }

    #[test]
    fn bypass_disable_flag_alone_still_enables_the_engine() {
        let cwd = std::env::temp_dir();
        let settings = serde_json::json!({"disableBypassPermissionsMode": true});
        assert!(!PermissionEngine::configuration_disables(
            &cwd,
            Some(&settings)
        ));
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("policy flag alone must enable the engine");
        assert_eq!(engine.mode(), PermissionMode::Workspace);
        assert!(engine.bypass_permissions_disabled());
    }

    #[test]
    fn deny_flag_wins_over_allow_setting() {
        let cwd = std::env::temp_dir();
        let settings = serde_json::json!({
            "mode": "default",
            "rules": [{"tool": "bash", "decision": "allow"}]
        });
        let flags = PermissionFlags {
            deny: vec!["bash".to_string()],
            ..Default::default()
        };
        let engine = PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags)
            .expect("engine");
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        assert!(engine.evaluate(&request).is_deny());
    }

    #[test]
    fn settings_rules_and_add_dirs_are_parsed() {
        let cwd = std::env::temp_dir();
        let settings = serde_json::json!({
            "rules": [
                {"command": ["git", "status"], "decision": "allow"},
                {"path": "/tmp/out", "decision": "deny", "reason": "no"}
            ],
            "addDirs": ["/tmp/extra"]
        });
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("rules enable the engine");
        assert_eq!(engine.policy().workspace_roots.len(), 2);
        let status = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "git status"}),
            &cwd,
        );
        assert!(engine.evaluate(&status).is_allow());
    }

    #[test]
    fn runtime_mode_and_rule_updates_take_effect() {
        let cwd = std::env::temp_dir();
        let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &cwd));
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        assert!(engine.evaluate(&request).is_ask());
        engine.set_mode(PermissionMode::BypassPermissions);
        assert!(engine.evaluate(&request).is_allow());
        engine.set_mode(PermissionMode::ReadOnly);
        assert!(engine.evaluate(&request).is_deny());
        let read_only_cmd =
            PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "ls"}), &cwd);
        assert!(engine.evaluate(&read_only_cmd).is_allow());
        let write = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "touch out.txt"}),
            &cwd,
        );
        assert!(engine.evaluate(&write).is_deny());
        engine.set_rules(vec![PermissionRule::tool("bash", RuleDecision::Allow)]);
        assert!(
            engine.evaluate(&write).is_deny(),
            "an explicit allow rule cannot override the read-only shell gate"
        );
    }

    #[test]
    fn cli_rule_syntax_is_parsed() {
        assert!(matches!(
            parse_cli_rule("read", RuleDecision::Allow),
            Some(PermissionRule::Tool { .. })
        ));
        assert!(matches!(
            parse_cli_rule("tool:mcp__*", RuleDecision::Allow),
            Some(PermissionRule::Tool { .. })
        ));
        assert!(matches!(
            parse_cli_rule("command:git status", RuleDecision::Deny),
            Some(PermissionRule::CommandPrefix { .. })
        ));
        assert!(matches!(
            parse_cli_rule("/tmp/extra", RuleDecision::Allow),
            Some(PermissionRule::PathPrefix { .. })
        ));
        assert!(parse_cli_rule("   ", RuleDecision::Allow).is_none());
    }

    #[test]
    fn exact_command_rules_match_only_the_same_command() {
        let rule = PermissionRule::exact_command("echo a; echo b", RuleDecision::Allow);
        let same = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "  echo a; echo b  "}),
            "/workspace",
        );
        assert!(rule.matches(&same));
        let different = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo a; echo b; rm -rf /"}),
            "/workspace",
        );
        assert!(!rule.matches(&different));
        let write =
            PermissionRequest::from_tool_call("write", &serde_json::json!({"path": "/x"}), "/w");
        assert!(!rule.matches(&write), "exact command 只匹配执行类工具");
    }

    #[test]
    fn rules_round_trip_through_settings_json() {
        let rules = vec![
            PermissionRule::command(
                vec!["git".to_string(), "status".to_string()],
                RuleDecision::Allow,
            ),
            PermissionRule::exact_command("echo a; echo b", RuleDecision::Allow),
            PermissionRule::path("/workspace/out", RuleDecision::Allow),
            PermissionRule::tool("mcp__*", RuleDecision::Deny).with_reason("no mcp"),
        ];
        let settings = serde_json::json!({ "rules": rules.iter().map(PermissionRule::to_settings_value).collect::<Vec<_>>() });
        let engine = PermissionEngine::from_settings_and_flags(
            "/workspace",
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("rules enable the engine");
        assert_eq!(engine.policy().rules, rules);
    }

    #[test]
    fn always_allow_rules_never_override_deny() {
        let cwd = std::env::temp_dir();
        let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &cwd));
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "git status"}),
            &cwd,
        );
        engine.add_rules(vec![PermissionRule::command(
            vec!["git".to_string(), "status".to_string()],
            RuleDecision::Allow,
        )]);
        engine.add_rules(vec![PermissionRule::command(
            vec!["git".to_string()],
            RuleDecision::Deny,
        )]);
        assert!(engine.evaluate(&request).is_deny());
    }

    /// 配置层接受的 `permissions.ask` / `permissions.defaultMode` /
    /// `permissions.additionalDirectories` 必须真正进入引擎。
    #[test]
    fn settings_ask_default_mode_and_additional_directories_are_enforced() {
        let cwd = std::env::temp_dir();
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&serde_json::json!({
                "ask": ["bash"],
                "additionalDirectories": ["/tmp/extra"]
            })),
            &PermissionFlags::default(),
        )
        .expect("ask/additionalDirectories enable the engine");
        assert_eq!(
            engine.policy().workspace_roots.len(),
            2,
            "additionalDirectories 必须加入工作区根"
        );
        let bash = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        assert!(
            engine.evaluate(&bash).is_ask(),
            "permissions.ask 里的 bash 规则必须生效"
        );

        // managed policy 常用的 `defaultMode: "read-only"` 必须等同 `mode`。
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&serde_json::json!({"defaultMode": "read-only"})),
            &PermissionFlags::default(),
        )
        .expect("defaultMode must enable the engine");
        assert_eq!(engine.mode(), PermissionMode::ReadOnly);
        assert!(engine.evaluate(&bash).is_deny());

        // `mode` 同时存在时优先。
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&serde_json::json!({"mode": "bypass", "defaultMode": "read-only"})),
            &PermissionFlags::default(),
        )
        .expect("mode wins over defaultMode");
        assert_eq!(engine.mode(), PermissionMode::BypassPermissions);
    }

    /// 「总是允许」的三个作用域都必须真正生效：显式 Ask 规则不能让 Local/Project
    /// 持久化的批准每次重新询问；普通 Allow 规则仍然不能覆盖 Ask。
    #[test]
    fn persisted_approvals_override_ask_rules_for_every_scope() {
        let cwd = std::env::temp_dir();
        let settings = serde_json::json!({"mode": "default", "ask": ["bash"]});
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "git status"}),
            &cwd,
        );

        // Session：会话批准在 Ask 规则之前检查（已有行为）。
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default(),
        )
        .expect("engine");
        assert!(engine.evaluate(&request).is_ask());
        engine.record_session_allow(&request);
        assert!(engine.evaluate(&request).is_allow());

        // Local / Project：规则写回 settings 后，重新构造的引擎也必须先于 Ask 规则应用。
        for scope in [ApprovalScope::Local, ApprovalScope::Project] {
            let rules = ApprovalDecision::AllowAlways { scope }.rules_for(&request);
            let persisted = serde_json::json!({
                "mode": "default",
                "ask": ["bash"],
                "rules": rules.iter().map(PermissionRule::to_settings_value).collect::<Vec<_>>(),
            });
            let engine = PermissionEngine::from_settings_and_flags(
                &cwd,
                Some(&persisted),
                &PermissionFlags::default(),
            )
            .expect("persisted approval enables the engine");
            assert!(
                engine.evaluate(&request).is_allow(),
                "{scope:?} 作用域的批准必须覆盖同名 Ask 规则"
            );
        }

        // 普通 Allow 规则（非审批生成）不能覆盖 Ask 规则：deny > ask > allow 不变。
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&serde_json::json!({
                "mode": "default",
                "ask": ["bash"],
                "rules": [{"tool": "bash", "decision": "allow"}]
            })),
            &PermissionFlags::default(),
        )
        .expect("engine");
        assert!(
            engine.evaluate(&request).is_ask(),
            "配置里的普通 Allow 规则仍然不能覆盖显式 Ask 规则"
        );
    }

    /// `.git`/`.kiana` 写入必须每次都询问；任何作用域的批准都不能绕过安全检查。
    #[test]
    fn protected_path_writes_always_ask_for_every_scope() {
        let workspace = tempfile::TempDir::new().expect("workspace");
        std::fs::create_dir_all(workspace.path().join(".git/hooks")).expect("git dir");
        std::fs::create_dir_all(workspace.path().join(".kiana")).expect("kiana dir");

        for relative in [".git/hooks/pre-commit", ".kiana/settings.json"] {
            let path = workspace.path().join(relative);
            let request = PermissionRequest::from_tool_call(
                "write",
                &serde_json::json!({ "path": path.to_string_lossy() }),
                workspace.path(),
            );
            let engine = PermissionEngine::new(PermissionPolicy::new(
                PermissionMode::Default,
                workspace.path().to_path_buf(),
            ));
            assert!(engine.evaluate(&request).is_ask(), "{relative}");
            assert!(
                !engine.approval_can_persist(&request),
                "{relative} 不能被「总是允许」记住"
            );

            // Session 作用域：记录批准后仍然重新询问（安全确认先于会话批准）。
            engine.record_session_allow(&request);
            assert!(
                engine.evaluate(&request).is_ask(),
                "{relative}: session 批准不能绕过安全检查"
            );

            // Local / Project：即使规则被写进设置，也仍然重新询问。
            for scope in [ApprovalScope::Local, ApprovalScope::Project] {
                let engine = PermissionEngine::new(PermissionPolicy::new(
                    PermissionMode::Default,
                    workspace.path().to_path_buf(),
                ));
                engine.add_rules(ApprovalDecision::AllowAlways { scope }.rules_for(&request));
                assert!(
                    engine.evaluate(&request).is_ask(),
                    "{relative}: {scope:?} 批准不能绕过安全检查"
                );
            }
        }
    }

    #[test]
    fn powershell_has_no_read_only_shell_classifier() {
        let cwd = std::env::temp_dir();
        let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::ReadOnly, &cwd));
        for (tool, allow) in [("bash", true), ("powershell", false)] {
            let request = PermissionRequest::from_tool_call(
                tool,
                &serde_json::json!({"command": "ls"}),
                &cwd,
            );
            assert_eq!(engine.evaluate(&request).is_allow(), allow, "{tool}");
        }
        for tool in ["bash", "powershell"] {
            let request = PermissionRequest::from_tool_call(
                tool,
                &serde_json::json!({"command": "echo hi"}),
                &cwd,
            );
            assert!(engine.evaluate(&request).is_deny(), "{tool}");
        }
        let engine = PermissionEngine::new(PermissionPolicy::new(
            PermissionMode::BypassPermissions,
            &cwd,
        ));
        for tool in ["bash", "powershell"] {
            let request = PermissionRequest::from_tool_call(
                tool,
                &serde_json::json!({"command": "echo hi"}),
                &cwd,
            );
            assert!(
                engine.evaluate(&request).is_allow(),
                "{tool} must follow the same bypass policy as bash"
            );
        }
    }
}
