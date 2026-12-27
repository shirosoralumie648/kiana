//! 写合同声明格式、解析与校验。

use std::collections::HashSet;

use kiana_mcp::Tool as McpTool;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::receipts::pointer_tokens;
use crate::builtins::mcp::config::McpExposure;

/// 配置错误里所有写合同诊断的统一前缀，便于 `/mcp` 与测试识别。
pub(in crate::builtins::mcp) const DIAGNOSTIC_PREFIX: &str = "writeContracts: ";

const DEFAULT_REFRESH_TIMEOUT_MS: u64 = 5_000;

fn default_refresh_timeout_ms() -> u64 {
    DEFAULT_REFRESH_TIMEOUT_MS
}

/// 合同模式：`conditional` 注入版本并拦截缺少回执的写入；`advisory` 只提示。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::builtins::mcp) enum WriteMode {
    #[default]
    Conditional,
    Advisory,
}

/// 读取结果里的版本来源：字段路径或头名，二选一。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::builtins::mcp) struct RevisionSource {
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub header: Option<String>,
}

/// 冲突识别规则：错误码、状态码、结构化字段、错误消息任一项命中即视为冲突。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::builtins::mcp) struct ConflictRule {
    #[serde(default)]
    pub error_codes: Vec<String>,
    #[serde(default)]
    pub status_codes: Vec<u16>,
    #[serde(default)]
    pub structured_fields: Vec<String>,
    #[serde(default)]
    pub message_contains: Vec<String>,
}

impl ConflictRule {
    fn is_empty(&self) -> bool {
        self.error_codes.is_empty()
            && self.status_codes.is_empty()
            && self.structured_fields.is_empty()
            && self.message_contains.is_empty()
    }
}

/// 一条写合同。字段名对应 `mcp.json` 里的 camelCase。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::builtins::mcp) struct WriteContract {
    pub read_tool: String,
    pub object_id_path: String,
    pub revision: RevisionSource,
    pub write_tool: String,
    pub write_object_argument: String,
    #[serde(default)]
    pub write_revision_argument: Option<String>,
    #[serde(default)]
    pub read_object_argument: Option<String>,
    #[serde(default)]
    pub mode: WriteMode,
    #[serde(default = "default_refresh_timeout_ms")]
    pub refresh_timeout_ms: u64,
    #[serde(default)]
    pub conflict: ConflictRule,
}

impl WriteContract {
    /// 冲突后重读时传给读工具的对象 ID 参数名。
    pub(in crate::builtins::mcp) fn read_object_argument(&self) -> &str {
        self.read_object_argument
            .as_deref()
            .unwrap_or(&self.write_object_argument)
    }

    fn validate(&self) -> Result<(), String> {
        if self.read_tool.trim().is_empty() {
            return Err("readTool 不能为空".to_owned());
        }
        if self.write_tool.trim().is_empty() {
            return Err("writeTool 不能为空".to_owned());
        }
        if self.read_tool == self.write_tool {
            return Err(format!(
                "readTool 与 writeTool 不能相同（{}）",
                self.read_tool
            ));
        }
        validate_argument_name("writeObjectArgument", &self.write_object_argument)?;
        if let Some(name) = &self.read_object_argument {
            validate_argument_name("readObjectArgument", name)?;
        }
        if let Some(name) = &self.write_revision_argument {
            validate_argument_name("writeRevisionArgument", name)?;
            if name == &self.write_object_argument {
                return Err("writeRevisionArgument 不能与 writeObjectArgument 相同".to_owned());
            }
        }
        validate_path("objectIdPath", &self.object_id_path)?;
        match (&self.revision.field, &self.revision.header) {
            (Some(field), None) => validate_path("revision.field", field)?,
            (None, Some(header)) => {
                if header.trim().is_empty() {
                    return Err("revision.header 不能为空".to_owned());
                }
            }
            (Some(_), Some(_)) => {
                return Err("revision.field 与 revision.header 只能填一个".to_owned());
            }
            (None, None) => {
                return Err("revision 需要 field 或 header".to_owned());
            }
        }
        if !(1..=30_000).contains(&self.refresh_timeout_ms) {
            return Err("refreshTimeoutMs 必须在 1 到 30000 之间".to_owned());
        }
        if self
            .conflict
            .error_codes
            .iter()
            .any(|code| code.trim().is_empty())
        {
            return Err("conflict.errorCodes 不能包含空字符串".to_owned());
        }
        if self
            .conflict
            .message_contains
            .iter()
            .any(|needle| needle.trim().is_empty())
        {
            return Err("conflict.messageContains 不能包含空字符串".to_owned());
        }
        for field in &self.conflict.structured_fields {
            validate_path("conflict.structuredFields", field)?;
        }
        if self.mode == WriteMode::Conditional {
            if self.write_revision_argument.is_none() {
                return Err("conditional 模式必须填写 writeRevisionArgument".to_owned());
            }
            if self.conflict.is_empty() {
                return Err("conditional 模式必须填写 conflict 规则".to_owned());
            }
        }
        Ok(())
    }
}

fn validate_argument_name(label: &str, name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name != name.trim() {
        return Err(format!("{label} 必须是非空且不含首尾空白的参数名"));
    }
    Ok(())
}

fn validate_path(label: &str, path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err(format!("{label} 不能为空"));
    }
    if path.starts_with('/') {
        pointer_tokens(path)
            .map(|_| ())
            .ok_or_else(|| format!("{label} 不是合法的 JSON pointer：{path}"))
    } else if path.contains('/') || path.contains('~') {
        Err(format!(
            "{label} 必须是以 / 开头的 JSON pointer 或顶层字段名：{path}"
        ))
    } else {
        Ok(())
    }
}

/// 解析并校验一台服务器的 `writeContracts`。
///
/// `tools` 为 `None` 表示连接还没拿到 `tools/list`：此时只报告语法错误，不启用任何合同，
/// 等工具列表就绪后重新解析。返回 `(启用的合同, 中文诊断)`。
pub(in crate::builtins::mcp) fn parse_write_contracts(
    server: &str,
    raw: Option<Value>,
    scope_allowed: bool,
    tools: Option<&[McpTool]>,
    is_enabled: &dyn Fn(&str) -> bool,
    exposure_for: &dyn Fn(&str) -> McpExposure,
) -> (Vec<WriteContract>, Vec<String>) {
    let Some(raw) = raw else {
        return (Vec::new(), Vec::new());
    };
    if !scope_allowed {
        return (
            Vec::new(),
            vec![format!(
                "{DIAGNOSTIC_PREFIX}服务器 \"{server}\" 的 writeContracts 只在全局或本机配置条目中生效，已忽略。"
            )],
        );
    }
    let entries = match raw {
        Value::Array(entries) => entries,
        _ => {
            return (
                Vec::new(),
                vec![format!(
                    "{DIAGNOSTIC_PREFIX}服务器 \"{server}\" 的 writeContracts 必须是数组。"
                )],
            );
        }
    };
    if entries.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut diagnostics = Vec::new();
    let mut parsed = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let contract: WriteContract = match serde_json::from_value(entry) {
            Ok(contract) => contract,
            Err(error) => {
                diagnostics.push(format!(
                    "{DIAGNOSTIC_PREFIX}服务器 \"{server}\" 的第 {} 条合同格式不正确：{error}",
                    index + 1
                ));
                continue;
            }
        };
        if let Err(error) = contract.validate() {
            diagnostics.push(format!(
                "{DIAGNOSTIC_PREFIX}服务器 \"{server}\" 的第 {} 条合同无效：{error}",
                index + 1
            ));
            continue;
        }
        parsed.push(contract);
    }
    let Some(tools) = tools else {
        return (Vec::new(), diagnostics);
    };
    let mut seen_write = HashSet::new();
    let mut enabled = Vec::new();
    for contract in parsed {
        let label = format!(
            "服务器 \"{server}\" 的合同 {} -> {}",
            contract.read_tool, contract.write_tool
        );
        let resolved = (
            resolve_contract_tool(
                &label,
                "读",
                &contract.read_tool,
                tools,
                is_enabled,
                exposure_for,
            ),
            resolve_contract_tool(
                &label,
                "写",
                &contract.write_tool,
                tools,
                is_enabled,
                exposure_for,
            ),
        );
        let (read_tool, write_tool) = match resolved {
            (Ok(read_tool), Ok(write_tool)) => (read_tool, write_tool),
            (Err(message), _) | (_, Err(message)) => {
                diagnostics.push(message);
                continue;
            }
        };
        if let Err(message) = check_contract_arguments(&label, &contract, read_tool, write_tool) {
            diagnostics.push(message);
            continue;
        }
        if !seen_write.insert(contract.write_tool.clone()) {
            diagnostics.push(format!(
                "{DIAGNOSTIC_PREFIX}{label}：写工具 \"{}\" 已有前一条合同生效，本条未启用。",
                contract.write_tool
            ));
            continue;
        }
        enabled.push(contract);
    }
    (enabled, diagnostics)
}

fn resolve_contract_tool<'a>(
    label: &str,
    role: &str,
    tool_name: &str,
    tools: &'a [McpTool],
    is_enabled: &dyn Fn(&str) -> bool,
    exposure_for: &dyn Fn(&str) -> McpExposure,
) -> Result<&'a McpTool, String> {
    let Some(tool) = tools.iter().find(|tool| tool.name == tool_name) else {
        return Err(format!(
            "{DIAGNOSTIC_PREFIX}{label}：{role}工具 \"{tool_name}\" 不在该服务器的 tools/list 中，已拒绝启用。"
        ));
    };
    if !is_enabled(&tool.name) {
        return Err(format!(
            "{DIAGNOSTIC_PREFIX}{label}：{role}工具 \"{tool_name}\" 已被 enabledTools/disabledTools 禁用，已拒绝启用。"
        ));
    }
    if exposure_for(&tool.name) == McpExposure::Hidden {
        return Err(format!(
            "{DIAGNOSTIC_PREFIX}{label}：{role}工具 \"{tool_name}\" 的 exposure 为 hidden，已拒绝启用。"
        ));
    }
    Ok(tool)
}

fn check_contract_arguments(
    label: &str,
    contract: &WriteContract,
    read_tool: &McpTool,
    write_tool: &McpTool,
) -> Result<(), String> {
    if !schema_has_argument(read_tool, contract.read_object_argument()) {
        return Err(format!(
            "{DIAGNOSTIC_PREFIX}{label}：读工具 \"{}\" 的输入 schema 没有参数 \"{}\"，已拒绝启用。",
            contract.read_tool,
            contract.read_object_argument()
        ));
    }
    if !schema_has_argument(write_tool, &contract.write_object_argument) {
        return Err(format!(
            "{DIAGNOSTIC_PREFIX}{label}：写工具 \"{}\" 的输入 schema 没有参数 \"{}\"，已拒绝启用。",
            contract.write_tool, contract.write_object_argument
        ));
    }
    if let Some(revision_argument) = &contract.write_revision_argument
        && !schema_has_argument(write_tool, revision_argument)
    {
        return Err(format!(
            "{DIAGNOSTIC_PREFIX}{label}：写工具 \"{}\" 的输入 schema 没有参数 \"{revision_argument}\"，已拒绝启用。",
            contract.write_tool
        ));
    }
    Ok(())
}

fn schema_has_argument(tool: &McpTool, name: &str) -> bool {
    tool.input_schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key(name))
}
