use std::path::PathBuf;

use crate::command;
use crate::path_glob::PathGlobPattern;
use crate::request::{ActionKind, PermissionRequest, path_is_inside};

use super::rule_domain::{
    domain_content_host, domain_matches, is_web_fetch_tool, validate_domain_pattern,
};
use super::{PermissionPolicy, PermissionRule, RuleDecision};

impl PermissionRule {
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
            } => command_prefix_matches(tokens, decision, request),
            Self::PathPrefix {
                prefix,
                actions,
                decision,
                ..
            } => path_prefix_matches(prefix, actions.as_deref(), decision, request),
            Self::PathGlob {
                pattern, decision, ..
            } => path_glob_matches(pattern, decision, request),
            Self::Domain { host, decision, .. } => domain_rule_matches(host, decision, request),
            Self::ExactCommand {
                command, decision, ..
            } => {
                request.action == ActionKind::Execute
                    && request
                        .command
                        .as_deref()
                        .is_some_and(|actual| match decision {
                            RuleDecision::Allow => {
                                !allow_rule_blocked(request) && actual.trim() == command.trim()
                            }
                            RuleDecision::Ask | RuleDecision::Deny => {
                                command::any_segment_matches_exact_kind(
                                    actual,
                                    command::ExactRestriction::Text(command),
                                    request_shell_kind(request),
                                )
                            }
                        })
            }
            Self::CommandWildcard {
                pattern, decision, ..
            } => command_wildcard_matches(pattern, decision, request),
            Self::ExactArgv { argv, decision, .. } => exact_argv_matches(argv, decision, request),
            // 审批规则只在生成它的工具来源上生效：同名自定义工具不能借用内建工具的批准
            // （反之亦然）。来源不一致时规则完全不匹配，Deny/Ask 也不会被错误收窄。
            Self::Approved { rule, builtin } => approved_rule_matches(rule, *builtin, request),
        }
    }
}

fn command_prefix_matches(
    tokens: &[String],
    decision: &RuleDecision,
    request: &PermissionRequest,
) -> bool {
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
                && single_simple_command_words(request)
                    .is_some_and(|words| command::command_starts_with_raw(words, tokens))
        }
        // Ask/Deny 保守处理：复合命令里任一段命中就按规则处理（同时比较原始词
        // 与剥掉 `sudo`/`env` 等包装后的词），否则 `echo hi; rm -rf ~` 或
        // `sudo rm -rf ~` 会绕过规则。PowerShell 用同一方言重新分段：
        // POSIX 会把 `\;` 当成转义，漏掉它后面的第二条语句。
        RuleDecision::Ask | RuleDecision::Deny => command::any_segment_starts_with_kind(
            request.command.as_deref().unwrap_or_default(),
            tokens,
            request_shell_kind(request),
        ),
    }
}

fn path_prefix_matches(
    prefix: &PathBuf,
    actions: Option<&[ActionKind]>,
    decision: &RuleDecision,
    request: &PermissionRequest,
) -> bool {
    if let Some(actions) = actions
        && !actions.contains(&request.action)
    {
        return false;
    }
    if !prefix.is_absolute() {
        // 缺少有效前缀时，Allow 不匹配，Deny/Ask 按动作保守匹配。
        return !matches!(decision, RuleDecision::Allow);
    }
    let inside = |path: &PathBuf| path_is_inside(path, std::slice::from_ref(prefix));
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

fn path_glob_matches(
    pattern: &PathGlobPattern,
    decision: &RuleDecision,
    request: &PermissionRequest,
) -> bool {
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

fn domain_rule_matches(host: &str, decision: &RuleDecision, request: &PermissionRequest) -> bool {
    let Ok(pattern) = validate_domain_pattern(host) else {
        return *decision != RuleDecision::Allow && is_web_fetch_tool(&request.tool_name);
    };
    let content_host = domain_content_host(request);
    let inferred = (*decision != RuleDecision::Allow
        && request.action == ActionKind::Execute
        && request.network)
        .then(|| super::network_domains::suggest_network_domains(request))
        .flatten();
    let mut hosts = request
        .hosts
        .iter()
        .map(String::as_str)
        .chain(content_host.as_deref())
        .chain(
            inferred
                .iter()
                .flat_map(|suggestion| suggestion.patterns.iter().map(String::as_str)),
        );
    let matches = |target| domain_matches(&pattern, target);
    match (decision, request.action) {
        (RuleDecision::Allow, ActionKind::Network) => {
            !allow_rule_blocked(request) && hosts.next().is_some_and(matches) && hosts.all(matches)
        }
        (RuleDecision::Ask | RuleDecision::Deny, ActionKind::Network) => hosts.any(matches),
        (RuleDecision::Ask | RuleDecision::Deny, ActionKind::Execute) => {
            request.analysis_incomplete || hosts.any(matches)
        }
        _ => false,
    }
}

fn command_wildcard_matches(
    pattern: &str,
    decision: &RuleDecision,
    request: &PermissionRequest,
) -> bool {
    if request.action != ActionKind::Execute {
        return false;
    }
    match decision {
        // Allow：只对单一简单命令生效；复合命令里的任一段不能借用通配规则。
        RuleDecision::Allow => {
            !allow_rule_blocked(request)
                && request.simple_command
                && request.shell.as_ref().is_none_or(|shell| shell.is_simple())
                && request
                    .command
                    .as_deref()
                    .is_some_and(|command| crate::shell::command_pattern_matches(pattern, command))
        }
        // Ask/Deny：复合命令/包装器/替换里的任一段命中就按规则处理。
        RuleDecision::Ask | RuleDecision::Deny => command::any_segment_matches_wildcard_kind(
            request.command.as_deref().unwrap_or_default(),
            pattern,
            request_shell_kind(request),
        ),
    }
}

fn exact_argv_matches(
    argv: &[String],
    decision: &RuleDecision,
    request: &PermissionRequest,
) -> bool {
    if request.action != ActionKind::Execute {
        return false;
    }
    match decision {
        // Approval is valid for just this one simple invocation.
        RuleDecision::Allow => {
            !precise_allow_rule_blocked(request)
                && single_simple_command_words(request)
                    .is_some_and(|words| !words.is_empty() && words == argv)
        }
        RuleDecision::Ask | RuleDecision::Deny => {
            request.command.as_deref().is_some_and(|actual| {
                command::any_segment_matches_exact_kind(
                    actual,
                    command::ExactRestriction::Argv(argv),
                    request_shell_kind(request),
                )
            })
        }
    }
}

fn approved_rule_matches(
    rule: &PermissionRule,
    builtin: bool,
    request: &PermissionRequest,
) -> bool {
    if request.builtin != builtin {
        return false;
    }
    // SEC-02：「总是允许」是对一条可判定命令的批准，不是对不可静态
    // 判定范围的一类命令的授权。`cat $KUBECONFIG` 的变量值在批准后
    // 被替换成任意路径，必须重新 Ask。
    //
    // 精确 argv 规则只对内联脚本例外：变量展开不是可批准的字面代码，
    // 网络/危险命令/不可信 shell 同样不可覆盖（见 precise_allow_rule_blocked）。
    let blocked = match rule {
        PermissionRule::ExactArgv {
            decision: RuleDecision::Allow,
            ..
        } => precise_allow_rule_blocked(request),
        PermissionRule::Tool { .. }
        | PermissionRule::CommandPrefix { .. }
        | PermissionRule::PathPrefix { .. }
        | PermissionRule::PathGlob { .. }
        | PermissionRule::Domain { .. }
        | PermissionRule::ExactCommand { .. }
        | PermissionRule::CommandWildcard { .. }
        | PermissionRule::ExactArgv {
            decision: RuleDecision::Ask | RuleDecision::Deny,
            ..
        }
        | PermissionRule::Approved { .. } => allow_rule_blocked(request),
    };
    !blocked && rule.matches(request)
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
pub(super) fn precise_allow_rule_blocked(request: &PermissionRequest) -> bool {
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
                    let kind = request_shell_kind(request);
                    crate::shell::has_dynamic_shell_syntax(command, kind)
                        || (kind == crate::shell::ShellKind::Posix
                            && crate::shell::read_only_argv(command, false).is_err())
                })))
}

/// 请求使用的 shell 方言；没有 shell 分析时使用工具名。
pub(super) fn request_shell_kind(request: &PermissionRequest) -> crate::shell::ShellKind {
    request
        .shell
        .as_ref()
        .map(|shell| shell.kind)
        .unwrap_or_else(|| crate::shell::ShellKind::from_tool_name(&request.tool_name))
}

/// Allow 前缀规则可用的词序列：单一简单命令的词。
pub(super) fn single_simple_command_words(request: &PermissionRequest) -> Option<&[String]> {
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
pub(super) fn virtual_operation_rule(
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

pub(super) fn tool_matches(pattern: &str, name: &str) -> bool {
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
