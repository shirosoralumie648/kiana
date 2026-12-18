//! Effective rule and workspace attribution from engine policy and settings.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use kiana_config::settings::{SettingsManager, permissions as permissions_settings};
use kiana_policy::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionRule, RuleDecision, RuleDiagnostic,
};
use serde_json::{Map, Value};

/// 一条规则的文件来源作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionRuleScope {
    /// `<agent-dir>/settings.json`。
    User,
    /// `<cwd>/.kiana/settings.json`（项目受信时才可写）。
    Project,
    /// `<cwd>/.kiana/settings.local.json`（项目受信时才可写）。
    Local,
    /// 管理员配置。
    Managed,
    /// 命令行授权。
    Cli,
    /// 文件里找不到来源：managed policy 或 `--allow/--deny`；不可在此删除。
    ManagedOrCli,
}

impl PermissionRuleScope {
    /// 稳定短标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
            Self::Local => "local",
            Self::Managed => "managed",
            Self::Cli => "CLI",
            Self::ManagedOrCli => "managed/cli",
        }
    }

    /// 是否是可编辑的文件作用域。
    pub fn is_editable(self) -> bool {
        matches!(self, Self::User | Self::Project | Self::Local)
    }
}

/// 一条有效规则及其来源/可删除性。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRuleEntry {
    /// 解析后的规则（引擎实际执行的形态）。
    pub rule: PermissionRule,
    /// 规则的规范 JSON 形态（[`PermissionRule::to_settings_value`]），删除/写回时用。
    pub raw: Value,
    /// 决策（与 `rule.decision()` 相同；便于按标签页分组）。
    pub decision: RuleDecision,
    /// 出现该规则的文件作用域（去重、按 user → project → local 的顺序）。
    pub scopes: Vec<PermissionRuleScope>,
    /// 是否可以在本面板删除（来源全部可编辑）。
    pub removable: bool,
}

/// 权限快照：面板渲染所需的全部只读数据。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PermissionSnapshot {
    /// 当前模式；`None` 表示权限层关闭（off）。
    pub mode: Option<PermissionMode>,
    /// managed policy 是否禁用 `bypass`。
    pub bypass_disabled: bool,
    /// 引擎里的有效规则（按规范 JSON 去重）。
    pub rules: Vec<PermissionRuleEntry>,
    /// 可写工作区根；第一项是会话 cwd，不可删除。
    pub workspace_roots: Vec<PathBuf>,
    /// 与 [`Self::workspace_roots`] 等长的来源标注；无法归因的根是 `[ManagedOrCli]`。
    pub workspace_scopes: Vec<Vec<PermissionRuleScope>>,
    /// 本会话「总是允许」的条目数。
    pub session_allow_count: usize,
    /// 文件读取/解析错误（头部 warning 展示，不阻断其余数据）。
    pub errors: Vec<String>,
}

/// 一层 settings 里的原始 `permissions` 对象。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionSettingsLayer {
    /// 该层的作用域。
    pub scope: PermissionRuleScope,
    /// `permissions` 对象；文件/字段不存在时是 `None`。
    pub permissions: Option<Value>,
}

impl PermissionSettingsLayer {
    /// 构造一层。
    pub fn new(scope: PermissionRuleScope, permissions: Option<Value>) -> Self {
        Self { scope, permissions }
    }
}

/// [`PermissionSnapshot::build`] 的输入。
#[derive(Debug, Clone, Default)]
pub struct PermissionSnapshotInput {
    /// 会话工作目录（相对路径/`~` 的解析基准，也是默认的第一工作区根）。
    pub cwd: PathBuf,
    /// 当前模式；`None` = 权限层关闭。
    pub mode: Option<PermissionMode>,
    /// managed policy 是否禁用 `bypass`。
    pub bypass_disabled: bool,
    /// 引擎里的有效规则。
    pub policy_rules: Vec<PermissionRule>,
    /// 引擎里的工作区根（引擎已做路径归一化；留空时回退到 `[cwd]`）。
    pub workspace_roots: Vec<PathBuf>,
    /// 本会话「总是允许」的条目数。
    pub session_allow_count: usize,
    /// settings 文件层（user/project/local）。
    pub layers: Vec<PermissionSettingsLayer>,
    /// 已知的文件读取/解析错误。
    pub errors: Vec<String>,
}

impl PermissionSnapshot {
    /// 从引擎策略与 settings 层组装快照。
    pub fn build(input: PermissionSnapshotInput) -> Self {
        let PermissionSnapshotInput {
            cwd,
            mode,
            bypass_disabled,
            policy_rules,
            workspace_roots,
            session_allow_count,
            layers,
            mut errors,
        } = input;

        let layer_rules = collect_layer_rules(&layers, &cwd, &mut errors);
        let rules = effective_rules(policy_rules, &layer_rules);
        let (roots, workspace_scopes) = workspace_attribution(workspace_roots, &layers, &cwd);

        Self {
            mode,
            bypass_disabled,
            rules,
            workspace_roots: roots,
            workspace_scopes,
            session_allow_count,
            errors,
        }
    }
}

fn collect_layer_rules(
    layers: &[PermissionSettingsLayer],
    cwd: &Path,
    errors: &mut Vec<String>,
) -> Vec<(PermissionRuleScope, PermissionRule)> {
    // 同一条配置可能出现在多层，按设置路径记录首次出现的规则诊断。
    let mut layer_rules: Vec<(PermissionRuleScope, PermissionRule)> = Vec::new();
    let mut seen_diagnostics: HashSet<String> = HashSet::new();
    for layer in layers {
        // `{"permissions": null}` 与“没有配置”等价（与 `read_permissions_file` 一致），
        // 不能当成形状错误。
        let Some(permissions) = &layer.permissions else {
            continue;
        };
        if permissions.is_null() {
            continue;
        }
        let Some(object) = permissions.as_object() else {
            errors.push(format!(
                "permissions in {} settings must be a JSON object",
                layer.scope.label()
            ));
            continue;
        };
        // 诊断前缀使用句首大写，形状错误仍使用现有的作用域标签。
        let mut diagnostic_scope = layer.scope.label().to_owned();
        if let Some(initial) = diagnostic_scope.get_mut(..1) {
            initial.make_ascii_uppercase();
        }
        for key in ["rules", "allow", "deny", "ask"] {
            let Some(value) = object.get(key) else {
                continue;
            };
            let Some(items) = value.as_array() else {
                errors.push(format!(
                    "permissions.{key} in {} settings must be an array",
                    layer.scope.label()
                ));
                if key == "rules" {
                    break;
                }
                continue;
            };
            let (parsed, diagnostics) = parse_permission_array(key, items, cwd);
            layer_rules.extend(parsed.into_iter().map(|rule| (layer.scope, rule)));
            for diagnostic in diagnostics {
                if seen_diagnostics.insert(diagnostic.key_path.clone()) {
                    errors.push(format!("{diagnostic_scope} settings: {diagnostic}"));
                }
            }
        }
    }
    layer_rules
}

fn effective_rules(
    policy_rules: Vec<PermissionRule>,
    layer_rules: &[(PermissionRuleScope, PermissionRule)],
) -> Vec<PermissionRuleEntry> {
    // 2. 有效规则 → 条目。`to_settings_value()` 是规则的规范键：同一规则出现在多层
    // 时它相等，因此既用来去重也用来写回/删除。
    let mut seen: Vec<Value> = Vec::new();
    let mut rules = Vec::new();
    for rule in policy_rules {
        let raw = rule.to_settings_value();
        if seen.contains(&raw) {
            continue;
        }
        seen.push(raw.clone());
        let mut scopes: Vec<PermissionRuleScope> = Vec::new();
        for (scope, parsed) in layer_rules {
            if parsed == &rule && !scopes.contains(scope) {
                scopes.push(*scope);
            }
        }
        let removable = !scopes.is_empty() && scopes.iter().all(|scope| scope.is_editable());
        if scopes.is_empty() {
            scopes.push(PermissionRuleScope::ManagedOrCli);
        }
        rules.push(PermissionRuleEntry {
            decision: rule.decision(),
            rule,
            raw,
            scopes,
            removable,
        });
    }
    rules
}

fn workspace_attribution(
    workspace_roots: Vec<PathBuf>,
    layers: &[PermissionSettingsLayer],
    cwd: &Path,
) -> (Vec<PathBuf>, Vec<Vec<PermissionRuleScope>>) {
    // 3. 工作区根归因。第一项固定是 cwd，不加来源（UI 显示 “always included”）。
    let mut roots = Vec::new();
    for root in workspace_roots {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    if roots.is_empty() {
        roots.push(cwd.to_path_buf());
    }
    let mut workspace_scopes: Vec<Vec<PermissionRuleScope>> = vec![Vec::new(); roots.len()];
    for (index, root) in roots.iter().enumerate().skip(1) {
        let resolved = resolve_workspace_path(cwd, root);
        let mut scopes: Vec<PermissionRuleScope> = Vec::new();
        for layer in layers {
            let Some(permissions) = &layer.permissions else {
                continue;
            };
            if permissions.is_null() {
                continue;
            }
            let Some(object) = permissions.as_object() else {
                continue;
            };
            for key in ["addDirs", "workspaceRoots", "additionalDirectories"] {
                let Some(items) = object.get(key).and_then(Value::as_array) else {
                    continue;
                };
                for item in items {
                    let Some(text) = item.as_str() else {
                        continue;
                    };
                    if !text.is_empty()
                        && workspace_path_matches(
                            &resolve_workspace_path(cwd, Path::new(text)),
                            &resolved,
                        )
                        && !scopes.contains(&layer.scope)
                    {
                        scopes.push(layer.scope);
                    }
                }
            }
        }
        if scopes.is_empty() {
            scopes.push(PermissionRuleScope::ManagedOrCli);
        }
        workspace_scopes[index] = scopes;
    }
    (roots, workspace_scopes)
}

/// 从 `SettingsManager` + local settings 文件读取三层 `permissions`。
pub fn collect_settings_layers(
    settings_manager: &SettingsManager,
    cwd: &Path,
) -> (Vec<PermissionSettingsLayer>, Vec<String>) {
    let mut layers = Vec::new();
    let mut errors = Vec::new();
    layers.push(PermissionSettingsLayer::new(
        PermissionRuleScope::User,
        settings_manager.get_global_settings().raw("permissions"),
    ));
    if settings_manager.is_project_trusted() {
        layers.push(PermissionSettingsLayer::new(
            PermissionRuleScope::Project,
            settings_manager.get_project_settings().raw("permissions"),
        ));
        let local_path = permissions_settings::local_settings_path(cwd);
        match permissions_settings::read_permissions_file(&local_path) {
            Ok(permissions) => layers.push(PermissionSettingsLayer::new(
                PermissionRuleScope::Local,
                permissions,
            )),
            Err(error) => errors.push(error.to_string()),
        }
    }
    (layers, errors)
}

/// 整个数组交给引擎，以保留启动时使用的解析规则及原始诊断索引。
fn parse_permission_array(
    key: &str,
    items: &[Value],
    cwd: &Path,
) -> (Vec<PermissionRule>, Vec<RuleDiagnostic>) {
    let settings = Value::Object(Map::from_iter([(
        key.to_string(),
        Value::Array(items.to_vec()),
    )]));
    let Some(engine) = PermissionEngine::from_settings_and_flags(
        cwd,
        Some(&settings),
        &PermissionFlags::default(),
    ) else {
        return (Vec::new(), Vec::new());
    };
    (engine.policy().rules, engine.rule_diagnostics())
}

/// 按引擎的设置规则解析单条 `rules` 条目。
pub fn parse_settings_rule_value(raw: &Value, cwd: &Path) -> Option<PermissionRule> {
    let (mut rules, _) = parse_permission_array("rules", std::slice::from_ref(raw), cwd);
    if rules.len() == 1 { rules.pop() } else { None }
}

/// 解析 `permissions.allow/deny/ask` 简写，并做与引擎一致的路径归一化。
#[cfg(test)]
fn parse_shorthand_rule_value(
    text: &str,
    decision: RuleDecision,
    cwd: &Path,
) -> Option<PermissionRule> {
    let key = match decision {
        RuleDecision::Allow => "allow",
        RuleDecision::Deny => "deny",
        RuleDecision::Ask => "ask",
    };
    let (mut rules, _) = parse_permission_array(key, &[Value::String(text.to_string())], cwd);
    if rules.len() == 1 { rules.pop() } else { None }
}

/// 规则的稳定展示文本。
pub fn display_rule_text(rule: &PermissionRule) -> String {
    rule.display_text()
}

/// 规则的原因文本；没有时返回 `None`。
pub fn rule_reason(rule: &PermissionRule) -> Option<&str> {
    match rule {
        PermissionRule::Tool { reason, .. }
        | PermissionRule::CommandPrefix { reason, .. }
        | PermissionRule::PathPrefix { reason, .. }
        | PermissionRule::PathGlob { reason, .. }
        | PermissionRule::Domain { reason, .. }
        | PermissionRule::ExactCommand { reason, .. }
        | PermissionRule::CommandWildcard { reason, .. }
        | PermissionRule::ExactArgv { reason, .. } => reason.as_deref(),
        PermissionRule::Approved { rule, .. } => rule_reason(rule),
    }
}

/// 按会话 cwd 解析工作区路径：与权限引擎使用同一套解析（`~`、`$HOME`、`@`、
pub(super) fn resolve_workspace_path(cwd: &Path, path: &Path) -> PathBuf {
    if path.as_os_str().is_empty() {
        return path.to_path_buf();
    }
    kiana_policy::resolve_permission_path(cwd, &path.to_string_lossy())
}

pub(crate) fn workspace_path_matches(left: &Path, right: &Path) -> bool {
    left == right
        || std::fs::canonicalize(left)
            .is_ok_and(|left| std::fs::canonicalize(right).is_ok_and(|right| left == right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorthand_and_object_rules_share_path_normalization() {
        let cwd = Path::new("/repo");
        let rule =
            serde_json::json!({"glob": "./src/**", "actions": ["read"], "decision": "allow"});
        assert_eq!(
            parse_shorthand_rule_value("Read(./src/**)", RuleDecision::Allow, cwd),
            parse_settings_rule_value(&rule, cwd),
        );
    }

    #[test]
    fn workspace_paths_use_the_engine_resolution() {
        let cwd = Path::new("/repo");
        // CLI 的 `@` 前缀必须与工具侧/权限引擎一样被去掉，否则合法目录会被判成
        // “不存在”（`/repo/@/tmp/extra`）。
        assert_eq!(
            resolve_workspace_path(cwd, Path::new("@/tmp/extra")),
            PathBuf::from("/tmp/extra")
        );
        assert_eq!(
            resolve_workspace_path(cwd, Path::new("generated")),
            PathBuf::from("/repo/generated")
        );
        assert_eq!(resolve_workspace_path(cwd, Path::new("")), PathBuf::new());
    }
}
