//! 技能 frontmatter 的原始字段映射（保留已知字段与未知字段）。

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 技能 frontmatter。TS: `skills.ts#SkillFrontmatter`。
///
/// TS 的索引签名允许任意未知字段；这里保留在 [`SkillFrontmatter::extra`] 里（插入序）。
///
/// 已知字段的类型用 [`serde_json::Value`] 而不是 `String`/`bool`，因为 TS 运行时不做类型
/// 校验：值可能不是字符串或布尔。原样保留后由加载逻辑按 `as_str` / `== Value::Bool(true)`
/// 判定，非法类型表现为“字段缺失”而不是反序列化失败。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillFrontmatter {
    /// `name`（TS 类型是 `string | undefined`；运行期不校验类型）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    /// `description`（TS 类型是 `string | undefined`；运行期不校验类型）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Value>,
    /// `disable-model-invocation`（必须是 YAML 布尔 `true` 才生效）。
    #[serde(
        rename = "disable-model-invocation",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub disable_model_invocation: Option<Value>,
    /// `allowed-tools`：激活期间授予的权限规则（字符串数组）。
    #[serde(
        rename = "allowed-tools",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub allowed_tools: Option<Value>,
    /// `model`：激活期间覆盖的模型别名/ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Value>,
    /// `effort`：激活期间覆盖的 thinking effort。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Value>,
    /// `context`：`inline`（默认）或 `fork`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// `agent`：fork 时使用的子代理名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Value>,
    /// `hooks`：激活期间安装的 hooks 配置（原样交给 hooks 模块）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Value>,
    /// `paths`：技能可见的条件 glob（字符串或字符串数组）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Value>,
    /// `user-invocable`：是否允许用户通过 `/skill` 触发（默认 `true`）。
    #[serde(
        rename = "user-invocable",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub user_invocable: Option<Value>,
    /// `arguments`：参数声明（字符串数组 / Map / `{name,required}` 数组）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value>,
    /// `argument-hint`：命令补全/帮助里显示的参数提示。
    #[serde(
        rename = "argument-hint",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub argument_hint: Option<Value>,
    /// `version`：技能版本号（可选，缺省时旧技能照常加载）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Value>,
    /// `requires`：依赖声明（MCP 服务、命令行工具、Kiana 工具；可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<Value>,
    /// 未知字段，原样保留。
    #[serde(flatten)]
    pub extra: IndexMap<String, Value>,
}

impl SkillFrontmatter {
    /// 从 `parse_frontmatter` 的键值表构造。
    ///
    /// 把已知 frontmatter 键搬进具名字段，其余键原样放进 [`SkillFrontmatter::extra`]；
    /// 遍历顺序沿用传入 map 的迭代顺序。
    pub fn from_map(map: &serde_json::Map<String, Value>) -> Self {
        let mut frontmatter = SkillFrontmatter::default();
        for (key, value) in map {
            match key.as_str() {
                "name" => frontmatter.name = Some(value.clone()),
                "description" => frontmatter.description = Some(value.clone()),
                "disable-model-invocation" => {
                    frontmatter.disable_model_invocation = Some(value.clone());
                }
                "allowed-tools" => frontmatter.allowed_tools = Some(value.clone()),
                "model" => frontmatter.model = Some(value.clone()),
                "effort" => frontmatter.effort = Some(value.clone()),
                "context" => frontmatter.context = Some(value.clone()),
                "agent" => frontmatter.agent = Some(value.clone()),
                "hooks" => frontmatter.hooks = Some(value.clone()),
                "paths" => frontmatter.paths = Some(value.clone()),
                "user-invocable" => frontmatter.user_invocable = Some(value.clone()),
                "arguments" => frontmatter.arguments = Some(value.clone()),
                "argument-hint" => frontmatter.argument_hint = Some(value.clone()),
                "version" => frontmatter.version = Some(value.clone()),
                "requires" => frontmatter.requires = Some(value.clone()),
                _ => {
                    frontmatter.extra.insert(key.clone(), value.clone());
                }
            }
        }
        frontmatter
    }
}
