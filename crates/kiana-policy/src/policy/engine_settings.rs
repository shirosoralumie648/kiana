use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_core::json::stringify_js_value;
use serde_json::{Map, Value};

use crate::mode::PermissionMode;
use crate::rule_parse::{RuleDiagnostic, RuleDisposition, RuleParseOutcome, RuleSeverity};

use super::rule_settings::{
    invalid_rule_entry, parse_text_rule, rule_from_settings_value_with_diagnostics,
    setting_rule_raw, synthesized_diagnostic,
};
use super::tool_authorization::ToolAuthorization;
use super::{PermissionEngine, PermissionFlags, PermissionPolicy, PermissionRule, RuleDecision};

impl PermissionEngine {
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
        if settings.is_some_and(|settings| settings.get("authorization").is_some()) {
            return false;
        }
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
        let value = settings?;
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
        let (rules, rule_keys, mut parse_diagnostics) = settings_rules(object);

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
        let authorization = object.get("authorization");
        if off && !settings_disable_bypass(value) && authorization.is_none() {
            return Some(None);
        }
        let mode =
            mode_value.map(|raw| PermissionMode::parse(raw).unwrap_or(PermissionMode::Default));
        // 规则、边界与额外目录只改变各自的配置，省略模式时仍使用工作区基线。
        let has_policy_settings = [
            "authorization",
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
        let authorization = authorization.map(ToolAuthorization::from_settings);
        if let Some(Err(error)) = &authorization {
            parse_diagnostics.push(RuleDiagnostic {
                key_path: "permissions.authorization".to_owned(),
                raw: String::new(),
                code: "invalid-tool-authorization".to_owned(),
                message: error.clone(),
                severity: RuleSeverity::Error,
                disposition: RuleDisposition::DowngradedToGlobal,
            });
        }
        let mut engine = Self::build(policy, parse_diagnostics, rule_keys);
        engine.authorization = authorization.map(Arc::new);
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
}

fn settings_rules(
    object: &Map<String, Value>,
) -> (
    Vec<PermissionRule>,
    Vec<Option<String>>,
    Vec<RuleDiagnostic>,
) {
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
    (rules, rule_keys, parse_diagnostics)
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
