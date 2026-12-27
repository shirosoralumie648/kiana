use crate::command;
use crate::mode::PermissionMode;
use crate::request::{ActionKind, PermissionRequest};

mod path_scope;

use super::mode_decision::{
    base_decision, is_protected_subpath, paths_strictly_within_workspace, paths_within_workspace,
    read_only_decision,
};
use super::rule_domain::is_web_fetch_tool;
use super::rule_matching::{
    precise_allow_rule_blocked, request_shell_kind, virtual_operation_rule,
};
use super::{PermissionDecision, PermissionEngine, PermissionPolicy, PermissionRule, RuleDecision};

impl PermissionRequest {
    /// Only reuse a network grant for a single, fully analysed built-in
    /// shell command. File operations and compound scripts need their own
    /// approval. The engine still applies deny rules and protected paths.
    pub fn simple_shell_network(&self) -> bool {
        self.builtin
            && self.tool_name == "bash"
            && self.network
            && self.simple_command
            && !self.analysis_incomplete
            && !self.is_dangerous()
            && self.paths.is_empty()
            // The conservative shell scanner also produces a file candidate
            // for URL tokens containing slashes. Ignore only those exact
            // candidates here, after the engine has checked path rules.
            && self.read_paths.iter().all(|path| self.command_tokens.iter().any(|token| {
                (token.starts_with("https://") || token.starts_with("http://"))
                    && !self.hosts.is_empty() && path == &crate::request::resolve_path(&self.cwd,token)
            }))
            && self.shell.as_ref().is_some_and(|s| s.is_trustworthy())
    }
}

impl PermissionEngine {
    /// 评估一次请求。
    ///
    /// `permissions.denyInsteadOfPrompting` 开启时，任何 `Ask` 都会在返回前改写成
    /// `Deny`：调用方没有可弹出的审批，`approval_can_persist` 也一并拒绝持久化。
    pub fn evaluate(&self, request: &PermissionRequest) -> PermissionDecision {
        self.evaluate_with_extra_allow_rules(request, &[])
    }

    /// Evaluates temporary allow rules at the same priority as configured allow rules.
    pub fn evaluate_with_extra_allow_rules(
        &self,
        request: &PermissionRequest,
        extra: &[(&str, &[PermissionRule])],
    ) -> PermissionDecision {
        self.enforce_prompt_policy(self.evaluate_with_boundaries(request, extra, None))
    }

    /// Evaluates a request with a temporary allow rule for a verified bundled read-only
    /// inspection tool. Configured Deny/Ask rules still win over the temporary allow.
    pub fn evaluate_with_temporary_allow_rules(
        &self,
        request: &PermissionRequest,
        temporary_allow: &[PermissionRule],
        reason: &str,
    ) -> PermissionDecision {
        self.enforce_prompt_policy(self.evaluate_with_boundaries(
            request,
            &[],
            Some((temporary_allow, reason)),
        ))
    }

    /// Returns a veto from the host-configured OAP and Cedar gates.
    pub fn authorization_denial(&self, request: &PermissionRequest) -> Option<PermissionDecision> {
        let reason = match self.authorization.as_deref()? {
            Ok(authorization) => authorization
                .check(self.authorization_caller.as_ref(), request)
                .err()?,
            Err(_) => "Cedar/OAP authorization configuration is invalid".to_owned(),
        };
        Some(PermissionDecision::Deny {
            reason: format!("Permission denied: {reason}."),
        })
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

    fn evaluate_with_boundaries(
        &self,
        request: &PermissionRequest,
        extra: &[(&str, &[PermissionRule])],
        temporary_allow: Option<(&[PermissionRule], &str)>,
    ) -> PermissionDecision {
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
        if let Some(decision) = self.early_denial(&policy, mode, request) {
            return decision;
        }
        if let Some(decision) = self.authorization_denial(request) {
            return decision;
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

        if let Some(decision) =
            self.rules_and_approval_decision(&policy, mode, request, extra, temporary_allow)
        {
            return decision;
        }

        let base = read_only.unwrap_or_else(|| base_decision(&policy, mode, request));
        // A network grant satisfies only the built-in workspace networking
        // prompt, after all managed policy, explicit asks and denials.
        if !self.deny_instead_of_prompting
            && mode == PermissionMode::Workspace
            && matches!(&base, PermissionDecision::Ask{reason,..} if reason == "command may access the network")
            && request.simple_shell_network()
            && self.shell_network_allowed(&request.cwd)
        {
            return PermissionDecision::Allow {
                reason: "Shell network approved for this session".to_owned(),
            };
        }
        if !self.deny_instead_of_prompting
            && matches!(&base, PermissionDecision::Ask { reason, .. }
                if Self::is_default_network_ask_reason(reason))
            && self.network_domains_allow_request(request, &policy)
        {
            return PermissionDecision::Allow {
                reason: "Shell network domains approved".to_owned(),
            };
        }
        base
    }

    fn early_denial(
        &self,
        policy: &PermissionPolicy,
        mode: PermissionMode,
        request: &PermissionRequest,
    ) -> Option<PermissionDecision> {
        if let Some(reason) =
            crate::request_floor_denial(request, &policy.workspace_roots, mode.is_bypass())
        {
            return Some(PermissionDecision::Deny { reason });
        }
        if !mode.is_bypass()
            && let Some(reason) = request.command.as_deref().and_then(|text| {
                command::catastrophic_reason_kind(text, request_shell_kind(request))
            })
        {
            return Some(PermissionDecision::Deny {
                reason: format!("Permission denied: command is blocked as destructive ({reason})."),
            });
        }

        if let Some(rule) = policy
            .rules
            .iter()
            .find(|rule| rule.decision() == RuleDecision::Deny && rule.matches(request))
        {
            return Some(PermissionDecision::Deny {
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
            });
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
            return Some(PermissionDecision::Deny {
                reason: format!("Permission denied: {}", diagnostic.summary()),
            });
        }

        // virtual operations：`cat`/`ls`/`curl`/重定向被映射成 read_file /
        // list_directory / web_fetch / write_file。Deny/Ask 型 Tool 规则因此也能约束
        // shell 的等价操作；Allow 不参与（避免用读规则扩大 shell 权限）。
        if let Some(reason) = virtual_operation_rule(policy, request, RuleDecision::Deny) {
            return Some(PermissionDecision::Deny { reason });
        }

        // 边界键：显式拒绝与 Deny 规则同级，bypass 下也生效；先于会话批准与
        // `.git`/`.kiana` Ask，因此「总是允许」不能把它改回 Ask/Allow。
        if let Some(reason) = self.boundary_denial(policy, request) {
            return Some(PermissionDecision::Deny { reason });
        }
        None
    }

    fn rules_and_approval_decision(
        &self,
        policy: &PermissionPolicy,
        mode: PermissionMode,
        request: &PermissionRequest,
        extra: &[(&str, &[PermissionRule])],
        temporary_allow: Option<(&[PermissionRule], &str)>,
    ) -> Option<PermissionDecision> {
        // 用户显式「总是允许」生成的规则先于 Ask 规则与 shell 分析检查，但**晚于**
        // Deny/灾难性命令与 .git/.kiana 安全检查：后者每次都必须重新确认。没有这一步，
        // Local/Project 作用域的批准在命中 Ask 规则时会永远无效（每次仍然询问），
        // 只有 Session 作用域因为会话批准检查更早而表现不同。
        if let Some(rule) = policy.rules.iter().find(|rule| {
            rule.is_approved() && rule.decision() == RuleDecision::Allow && rule.matches(request)
        }) {
            return Some(PermissionDecision::Allow {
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
            });
        }

        if self.reusable_in_session(request, mode) && self.is_session_allowed(request) {
            return Some(PermissionDecision::Allow {
                reason: format!(
                    "Previously approved for this session: {}",
                    request.approval_key()
                ),
            });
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
            return Some(PermissionDecision::Ask { prompt, reason });
        }

        if let Some(reason) = virtual_operation_rule(policy, request, RuleDecision::Ask) {
            return Some(PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason,
            });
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
            return Some(PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "shell command analysis is {status}; refusing to apply allow rules until the command is reviewed"
                ),
            });
        }

        allow_rules_decision(policy, request, temporary_allow, extra)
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
        if request.action == ActionKind::Execute
            && (precise_allow_rule_blocked(request)
                || (command::has_inline_interpreter_script(&request.command_tokens)
                    && PermissionRule::exact_argv_for(request, RuleDecision::Allow).is_none()))
        {
            return false;
        }
        !(matches!(request.action, ActionKind::Execute | ActionKind::Write)
            && request
                .paths
                .iter()
                .any(|path| is_protected_subpath(path, &policy.workspace_roots)))
    }
}

fn allow_rules_decision(
    policy: &PermissionPolicy,
    request: &PermissionRequest,
    temporary_allow: Option<(&[PermissionRule], &str)>,
    extra: &[(&str, &[PermissionRule])],
) -> Option<PermissionDecision> {
    let matches_allow = |rule: &PermissionRule| {
        rule.decision() == RuleDecision::Allow
            // 完整复合命令可通过显式审批放行。普通精确 Allow 只适用简单命令。
            && (request.simple_command || !matches!(rule, PermissionRule::ExactCommand { .. }))
                && rule.matches(request)
    };
    if let Some(rule) = policy.rules.iter().find(|rule| matches_allow(rule)) {
        return Some(PermissionDecision::Allow {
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
        });
    }
    if let Some((temporary_allow, reason)) = temporary_allow
        && temporary_allow.iter().any(matches_allow)
    {
        return Some(PermissionDecision::Allow {
            reason: reason.to_owned(),
        });
    }
    extra
        .iter()
        .find(|(_, rules)| rules.iter().any(matches_allow))
        .map(|(label, _)| PermissionDecision::Allow {
            reason: format!("Allowed by active skill \"{label}\"."),
        })
}
