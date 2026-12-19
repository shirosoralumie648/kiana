use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use crate::cedar_engine::CedarPrincipal;
use crate::mode::PermissionMode;
use crate::path_glob::{CompiledGlob, GlobRoots, compile};
use crate::read_only::ReadOnlyShellConfig;
use crate::request::PermissionRequest;
use crate::rule_parse::{RuleDiagnostic, RuleDisposition, RuleSeverity};

use super::{PermissionEngine, PermissionPolicy, PermissionRule, RuleDecision};

impl PermissionEngine {
    /// 用策略构造。
    pub fn new(policy: PermissionPolicy) -> Self {
        Self::build(policy, Vec::new(), Vec::new())
    }

    pub(super) fn build(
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
            authorization: None,
            authorization_caller: None,
        }
    }

    /// Copy the host's permission restrictions and bind tool authorization to the caller.
    pub fn inherit_tool_authorization(&mut self, parent: &Self, caller: CedarPrincipal) {
        self.inherit_restrictions(parent, Some(caller));
    }

    /// Derive a permission engine for another caller without carrying over session approvals.
    pub fn derive_child(&self, policy: PermissionPolicy, caller: CedarPrincipal) -> Self {
        let mut engine = Self::new(policy);
        engine.inherit_tool_authorization(self, caller);
        engine
    }

    /// Rebuild the policy without session approvals, retaining the host restrictions and caller.
    pub fn with_policy_snapshot(&self, policy: PermissionPolicy) -> Self {
        let mut engine = Self::new(policy);
        engine.inherit_restrictions(self, self.authorization_caller.clone());
        engine
    }

    fn inherit_restrictions(&mut self, parent: &Self, caller: Option<CedarPrincipal>) {
        self.authorization = parent.authorization.clone();
        self.authorization_caller = caller;
        self.bypass_disabled = parent.bypass_disabled;
        self.block_reads_outside_workspace = parent.block_reads_outside_workspace;
        self.block_writes_outside_workspace = parent.block_writes_outside_workspace;
        self.deny_instead_of_prompting = parent.deny_instead_of_prompting;
        self.set_read_only_shell_config(
            parent
                .read_only_shell
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        );
        if self.glob_home != parent.glob_home {
            self.set_glob_home(parent.glob_home.clone());
        }
        self.set_mode(self.mode());
    }

    /// 显式设置 glob 的主目录，并用新的主目录重新编译路径 glob。
    pub fn with_glob_home(mut self, home: Option<PathBuf>) -> Self {
        self.set_glob_home(home);
        self.clear_session_allow();
        self
    }

    fn set_glob_home(&mut self, home: Option<PathBuf>) {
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
    pub(super) fn allowed_mode(&self, mode: PermissionMode) -> PermissionMode {
        if self.bypass_disabled && mode.is_bypass() {
            PermissionMode::Default
        } else {
            mode
        }
    }

    pub(super) fn normalize_updated_rules(&self, policy: &mut PermissionPolicy, first_rule: usize) {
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

    /// Store an explicit interactive shell-network grant. The namespace is
    /// separate from ordinary command approvals and cleared on a mode change.
    pub fn record_shell_network(&self, cwd: &Path) {
        self.session_allow
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(format!("shell-network:{}", cwd.display()));
    }

    /// Is shell networking currently approved in this workspace?
    pub fn shell_network_allowed(&self, cwd: &Path) -> bool {
        self.session_allow
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&format!("shell-network:{}", cwd.display()))
    }

    /// 当前会话是否已批准该请求。
    pub fn is_session_allowed(&self, request: &PermissionRequest) -> bool {
        self.session_allow
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&request.approval_key())
    }
}
