//! 计划模式的配置形状、默认值与有效目录解析。

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use kiana_permissions::{PermissionRequest, resolve_permission_path};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

use super::schema::{FieldTypeSchema, settings_enum, settings_object};
use super::strict::{FieldConstraint, FieldKind, FieldSchema};

const MAX_IN_PROGRESS: (u32, u32) = (1, 4);
const MAX_STEPS: (u32, u32) = (1, 100);
const TTL_SECONDS: (u32, u32) = (60, 86_400);

const DEFAULT_ALLOW: &[&str] = &[
    "git status",
    "git diff",
    "git log",
    "git show",
    "git branch",
    "git rev-parse",
    "ls",
    "pwd",
    "cat",
    "head",
    "tail",
    "rg",
    "grep",
    "find",
    "sed -n",
    "wc",
    "file",
    "stat",
    "date",
];
const DEFAULT_DENY: &[&str] = &[
    "rm",
    "rmdir",
    "mv",
    "cp",
    "dd",
    "tee",
    "truncate",
    "chmod",
    "chown",
    "kill",
    "pkill",
    "sudo",
    "git commit",
    "git push",
    "git checkout",
    "git reset",
    "git clean",
    "git stash",
    "npm",
    "pnpm",
    "yarn",
    "cargo build",
    "cargo run",
    "cargo test",
    "cargo check",
    "cargo install",
];

settings_enum! {
    /// 计划模式的审批档位。
    pub enum PlanMode {
        Off = "off",
        Advisory = "advisory",
        Approval = "approval",
        Strict = "strict",
    }
}

settings_enum! {
    /// 计划步骤跟踪方式。
    pub enum PlanTracking {
        UpdatePlan = "update_plan",
        TodoWrite = "todo_write",
        TaskTools = "task_tools",
        Off = "off",
    }
}

settings_enum! {
    /// 将计划步骤注入上下文的时机。
    pub enum PlanContextInject {
        Off = "off",
        Auto = "auto",
        Always = "always",
    }
}

settings_enum! {
    /// 审批界面预选项。
    pub enum PlanApprovalChoice {
        KeepPlanning = "keep_planning",
        AcceptManual = "accept_manual",
        AcceptAuto = "accept_auto",
    }
}

/// 应用默认值与路径校验后的计划设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanningSettings {
    pub plan_mode: PlanMode,
    pub tracking: PlanTracking,
    pub plans_directory: PathBuf,
    pub max_in_progress: u32,
    pub require_reconcile: bool,
    pub context: PlanContextSettings,
    pub approval: PlanApprovalSettings,
    pub read_only_shell: ReadOnlyShellSettings,
}

/// 注入会话上下文的计划步骤。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanContextSettings {
    pub inject: PlanContextInject,
    pub max_steps: u32,
    pub include_completed: bool,
}

/// 退出计划模式的审批设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanApprovalSettings {
    pub ttl_seconds: u32,
    /// v1 保留该选项，清空上下文由 WP14 实现。
    pub clear_context_on_accept: bool,
    pub default_choice: PlanApprovalChoice,
}

/// 计划模式下的 Shell 命令前缀列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOnlyShellSettings {
    pub enabled: bool,
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

settings_object! {
    /// 可省略字段的原始计划配置，保留未知或类型不符的 JSON 值。
    pub struct PlanningSettingsInput {
        plan_mode: PlanMode = "planMode",
        tracking: PlanTracking = "tracking",
        plans_directory: String = "plansDirectory" => FieldSchema::nullable_string(),
        max_in_progress: f64 = "maxInProgress" => FieldSchema::bounded_integer(MAX_IN_PROGRESS),
        require_reconcile: bool = "requireReconcile",
        context: PlanContextInput = "context" => closed_object::<PlanContextInput>(),
        approval: PlanApprovalInput = "approval" => closed_object::<PlanApprovalInput>(),
        read_only_shell: ReadOnlyShellInput = "readOnlyShell" => closed_object::<ReadOnlyShellInput>(),
    }
}

settings_object! {
    pub struct PlanContextInput {
        inject: PlanContextInject = "inject",
        max_steps: f64 = "maxSteps" => FieldSchema::bounded_integer(MAX_STEPS),
        include_completed: bool = "includeCompleted",
    }
}

settings_object! {
    pub struct PlanApprovalInput {
        ttl_seconds: f64 = "ttlSeconds" => FieldSchema::bounded_integer(TTL_SECONDS),
        clear_context_on_accept: bool = "clearContextOnAccept",
        default_choice: PlanApprovalChoice = "defaultChoice",
    }
}

settings_object! {
    pub struct ReadOnlyShellInput {
        enabled: bool = "enabled",
        allow: Vec<String> = "allow",
        deny: Vec<String> = "deny",
    }
}

fn closed_object<T: FieldTypeSchema>() -> FieldSchema {
    FieldSchema {
        allow_unknown: false,
        ..T::schema()
    }
}

pub(super) fn planning_schema() -> FieldSchema {
    closed_object::<PlanningSettingsInput>()
}

/// 从运行时使用的字段约束生成编辑器 schema。
pub(super) fn json_schema() -> Value {
    fn property(schema: &FieldSchema) -> Value {
        match schema.constraint {
            Some(FieldConstraint::Nullable) => return json!({"type": ["string", "null"]}),
            Some(FieldConstraint::IntegerRange(min, max)) => {
                return json!({"type": "integer", "minimum": min, "maximum": max});
            }
            None => {}
        }
        match &schema.kind {
            FieldKind::Bool => json!({"type": "boolean"}),
            FieldKind::String => json!({"type": "string"}),
            FieldKind::Enum(values) => json!({"type": "string", "enum": values}),
            FieldKind::Array => json!({
                "type": "array",
                "items": schema.items.as_deref().map(property),
            }),
            FieldKind::Object => {
                let properties = schema
                    .fields
                    .iter()
                    .map(|(key, schema)| (key.clone(), property(schema)))
                    .collect::<serde_json::Map<_, _>>();
                json!({
                    "type": "object",
                    "additionalProperties": schema.allow_unknown,
                    "properties": properties,
                })
            }
            kind => unreachable!("unhandled planning schema field: {kind:?}"),
        }
    }
    property(&planning_schema())
}

impl PlanningSettingsInput {
    pub(super) fn resolve(self, plans_directory: PathBuf) -> PlanningSettings {
        let context = self.context.unwrap_or_default();
        let approval = self.approval.unwrap_or_default();
        let shell = self.read_only_shell.unwrap_or_default();
        PlanningSettings {
            plan_mode: self.plan_mode.unwrap_or(PlanMode::Approval),
            tracking: self.tracking.unwrap_or(PlanTracking::UpdatePlan),
            plans_directory,
            max_in_progress: bounded_or(self.max_in_progress, MAX_IN_PROGRESS, 1),
            require_reconcile: self.require_reconcile.unwrap_or(true),
            context: PlanContextSettings {
                inject: context.inject.unwrap_or(PlanContextInject::Auto),
                max_steps: bounded_or(context.max_steps, MAX_STEPS, 20),
                include_completed: context.include_completed.unwrap_or(false),
            },
            approval: PlanApprovalSettings {
                ttl_seconds: bounded_or(approval.ttl_seconds, TTL_SECONDS, 600),
                clear_context_on_accept: approval.clear_context_on_accept.unwrap_or(false),
                default_choice: approval
                    .default_choice
                    .unwrap_or(PlanApprovalChoice::KeepPlanning),
            },
            read_only_shell: ReadOnlyShellSettings {
                enabled: shell.enabled.unwrap_or(true),
                allow: shell.allow.unwrap_or_else(|| {
                    DEFAULT_ALLOW
                        .iter()
                        .map(|item| (*item).to_owned())
                        .collect()
                }),
                deny: shell.deny.unwrap_or_else(|| {
                    DEFAULT_DENY.iter().map(|item| (*item).to_owned()).collect()
                }),
            },
        }
    }
}

fn bounded_or(value: Option<f64>, (min, max): (u32, u32), default: u32) -> u32 {
    value
        .filter(|value| value.fract() == 0.0 && (f64::from(min)..=f64::from(max)).contains(value))
        .map_or(default, |value| value as u32)
}

/// 按权限层的工作区规则检查计划文件未来要写入的位置。
pub(super) fn resolve_plans_directory(
    directory: &str,
    cwd: &Path,
    agent_dir: &Path,
    permissions: Option<&Value>,
) -> Option<PathBuf> {
    let workspace_roots = ["addDirs", "workspaceRoots", "additionalDirectories"]
        .into_iter()
        .filter_map(|key| permissions?.get(key)?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(|path| resolve_permission_path(cwd, path))
        .filter(|path| path.is_absolute());
    let roots: Vec<_> = [cwd.to_path_buf(), agent_dir.to_path_buf()]
        .into_iter()
        .chain(workspace_roots)
        .collect();
    let request = PermissionRequest::from_tool_call("write", &json!({ "path": directory }), cwd);
    if request.paths_inside(&roots) {
        request.paths.into_iter().next()
    } else {
        None
    }
}
