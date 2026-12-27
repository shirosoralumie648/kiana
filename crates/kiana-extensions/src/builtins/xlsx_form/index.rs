//! extensions/xlsx-form/index.ts：把 `xlsx_form` 注册为内置扩展。
//!
//! 工厂只注册一个 `ToolDefinition`（`name = "xlsx_form"`，`default_active = Some(false)`）。
//! 执行器把参数原样交给 `kiana_tools::office::xlsx_form::run_action`，把返回的可读文本放进
//! `AgentToolResult::content`，结构化结果放进 `details`。工具本身不做 IO，路径都相对
//! `ctx.cwd()` 解析。

use std::path::Path;
use std::sync::Arc;

use kiana_agent_core::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionApi;
use kiana_ext_api::{BoxFuture, ExtensionFactory, ExtensionToolContextApi};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// `xlsx_form` 的工具名（同时是注册名与模型调用名）。
pub const XLSX_FORM_TOOL_NAME: &str = "xlsx_form";

/// `xlsx_form` 的宿主守卫回调：返回 `Some(原因)` 就拒绝这次调用。
pub type XlsxFormGuardFn = Arc<dyn Fn(Value) -> BoxFuture<'static, Option<String>> + Send + Sync>;

/// 宿主注入的 `xlsx_form` 守卫。
///
/// `call` 在每次执行前判一次；`anchor` 是配套的宿主状态，扩展只负责在会话存活期间
/// 保活（`call` 通常只持弱引用，强引用放在这里，避免宿主状态和工具定义成环）。
pub struct XlsxFormGuard {
    /// 判定回调。
    pub call: XlsxFormGuardFn,
    /// 保活用的宿主状态。
    pub anchor: Arc<dyn std::any::Any + Send + Sync>,
}

const XLSX_FORM_DESCRIPTION: &str = "Excel 模板填写：先预览每个值会写到哪一格，再写一份新的输出副本，然后重新打开校验；填错时只修疑似区域。\
action=preview 只读扫描模板，按标签找候选格并给出待填清单（不写文件）；\
action=fill 按计划写新输出副本（不覆盖模板，输出已存在会拒绝）；\
action=verify 重新读磁盘核对输出与计划；\
action=repair 只在 suspect_region 里从模板恢复并按计划重填（apply=false 只预览，apply=true 才落盘）。";

fn xlsx_form_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["preview", "fill", "verify", "repair"],
                "description": "要做的动作：preview 只读预览；fill 写新输出副本；verify 重新打开校验；repair 局部修复。"
            },
            "template": {"type": "string", "description": "模板 xlsx 路径（相对当前工作目录）。"},
            "output": {"type": "string", "description": "输出 xlsx 路径；fill、verify、repair 用。"},
            "items": {
                "type": "array",
                "description": "preview 的待填项：label 标签文字、value 要填的值、source 来源、occurrence 第几次出现（1-based）、cell 显式目标格（如 申请表!E16）。",
                "items": {
                    "type": "object",
                    "properties": {
                        "label": {"type": "string"},
                        "value": {"description": "要写入单元格的值（字符串、数字或布尔）。"},
                        "source": {"type": "string"},
                        "occurrence": {"type": "integer"},
                        "sheet": {"type": "string", "description": "可选：只在指定工作表里找这个 label。"},
                        "cell": {"type": "string"}
                    },
                    "required": ["label", "value"]
                }
            },
            "preserve": {
                "type": "array",
                "items": {"type": "string"},
                "description": "不能写的区域，如 申请表!A1:B2。"
            },
            "plan": {"type": "object", "description": "preview 返回的 plan 对象。"},
            "plan_path": {"type": "string", "description": "计划文件路径；给出时 preview 写出，fill、verify、repair 读取并更新。"},
            "suspect_region": {
                "type": "object",
                "description": "repair 的疑似区域 {sheet, range}。",
                "properties": {
                    "sheet": {"type": "string"},
                    "range": {"type": "string"}
                },
                "required": ["sheet", "range"]
            },
            "apply": {"type": "boolean", "description": "repair 是否真的写回输出（默认 false，只预览）。"}
        },
        "required": ["action"]
    })
}

/// `create_xlsx_form_tool_definition()`：构造 `xlsx_form` 的 `ToolDefinition`。
///
/// `default_active` 为 `Some(false)`：和 `codemode`、`tool_search` 一样，默认不进入 active
/// 集合，需要 `--tools` / `defaultTools` / `setActiveTools()` 才会声明给模型。
pub fn create_xlsx_form_tool_definition() -> ToolDefinition {
    tool_definition_with_guard(None)
}

fn tool_definition_with_guard(guard: Option<XlsxFormGuardFn>) -> ToolDefinition {
    ToolDefinition {
        name: XLSX_FORM_TOOL_NAME.to_string(),
        label: XLSX_FORM_TOOL_NAME.to_string(),
        description: XLSX_FORM_DESCRIPTION.to_string(),
        prompt_snippet: Some(
            "Preview where each Excel template value lands, fill a copy, verify, or repair one suspect region"
                .to_string(),
        ),
        prompt_guidelines: None,
        parameters: xlsx_form_schema(),
        constrained_sampling: None,
        #[cfg(feature = "tui")]
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(false),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(XlsxFormExecutable { guard }),
        #[cfg(feature = "tui")]
        render_call: None,
        #[cfg(feature = "tui")]
        render_result: None,
    }
}

/// `xlsx_form` 的执行器：把参数转发给 `kiana_tools::office::xlsx_form::run_action`。
struct XlsxFormExecutable {
    guard: Option<XlsxFormGuardFn>,
}

impl ToolDefinitionExecute for XlsxFormExecutable {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let cancel = ctx.signal().or_else(|| signal.cloned());
            if cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                return Err(AgentToolError {
                    message: "已取消".to_string(),
                    name: None,
                    stack: None,
                });
            }
            if let Some(guard) = &self.guard
                && let Some(message) = guard(params.clone()).await
            {
                return Err(AgentToolError {
                    message,
                    name: None,
                    stack: None,
                });
            }
            let cwd = ctx.cwd().to_path_buf();
            run_xlsx_form(&cwd, params, cancel.as_ref())
        })
    }
}

/// 在 `cwd` 下执行一次 `xlsx_form` 动作并包装成 `AgentToolResult`。
fn run_xlsx_form(
    cwd: &Path,
    params: Value,
    cancel: Option<&CancellationToken>,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    match kiana_tools::office::xlsx_form::run_action_cancellable(cwd, &params, cancel) {
        Ok(outcome) => Ok(AgentToolResult {
            content: vec![kiana_ai::types::UserContentBlock::Text(
                kiana_ai::types::TextContent {
                    kind_text: kiana_ai::types::TextKind::Text,
                    text: outcome.text,
                    text_signature: None,
                },
            )],
            details: outcome.details,
            structured_content: None,
            usage: None,
            is_error: None,
            terminate: None,
        }),
        Err(error) => Err(AgentToolError {
            message: error.to_string(),
            name: None,
            stack: None,
        }),
    }
}

/// `createXlsxFormExtension()`：返回注册 `xlsx_form` 的 [`ExtensionFactory`]。
///
/// 工厂每次被调用都会重新构造一份 `ToolDefinition` 并注册到传入的 `ExtensionApi`。
/// 和 `tool_search` 一样，注册后用一个 `spawn_local` 任务持有 `Arc<dyn ExtensionApi>`，
/// 直到 `bridge_lifetime` 的停止信号（会话关闭 / runtime 失效）才释放。
pub fn create_xlsx_form_extension() -> ExtensionFactory {
    create_xlsx_form_extension_with_guard(None)
}

/// 和 [`create_xlsx_form_extension`] 一样，另带一个宿主注入的守卫。
///
/// 工厂闭包持有 `guard.anchor`（和加载器同寿），工具定义只拿到 `guard.call`。
pub fn create_xlsx_form_extension_with_guard(guard: Option<XlsxFormGuard>) -> ExtensionFactory {
    Arc::new(move |kiana: Arc<dyn ExtensionApi>| {
        let call = guard.as_ref().map(|guard| Arc::clone(&guard.call));
        let anchor = guard.as_ref().map(|guard| Arc::clone(&guard.anchor));
        Box::pin(async move {
            let stop = crate::builtins::bridge_lifetime(kiana.as_ref());
            kiana.register_tool(tool_definition_with_guard(call));
            tokio::task::spawn_local(async move {
                let _kiana = kiana;
                let _anchor = anchor;
                stop.cancelled().await;
            });
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_metadata_is_xlsx_form_and_inactive_by_default() {
        let definition = create_xlsx_form_tool_definition();
        assert_eq!(definition.name, XLSX_FORM_TOOL_NAME);
        assert_eq!(definition.default_active, Some(false));
        assert!(definition.parameters.is_object());
        let actions = definition.parameters["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum");
        assert_eq!(actions.len(), 4);
        assert!(actions.iter().any(|action| action == "preview"));
        assert!(actions.iter().any(|action| action == "fill"));
        assert!(actions.iter().any(|action| action == "verify"));
        assert!(actions.iter().any(|action| action == "repair"));
    }

    #[test]
    fn run_xlsx_form_reports_invalid_action_as_tool_error() {
        let dir = tempfile::tempdir().unwrap();
        let error = run_xlsx_form(dir.path(), json!({"action": "nope"}), None).unwrap_err();
        assert!(error.message.contains("preview"));
    }

    fn sample_xlsx() -> Vec<u8> {
        let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData></worksheet>"#;
        let workbook = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="申请表" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let entries: Vec<kiana_core::zip::ZipEntry> = [
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", rels),
            ("xl/worksheets/sheet1.xml", sheet),
        ]
        .into_iter()
        .map(|(name, data)| kiana_core::zip::ZipEntry {
            name: name.to_string(),
            data: data.as_bytes().to_vec(),
        })
        .collect();
        kiana_core::zip::create_zip_archive(&entries).expect("create zip archive")
    }

    #[test]
    fn run_xlsx_form_preview_returns_text_and_details() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("模板.xlsx"), sample_xlsx()).unwrap();
        let result = run_xlsx_form(
            dir.path(),
            json!({"action": "preview", "template": "模板.xlsx", "items": [{"label": "姓名", "value": "张三"}]}),
            None,
        )
        .unwrap();
        assert!(result.content.iter().any(|block| match block {
            kiana_ai::types::UserContentBlock::Text(text) => text.text.contains("姓名"),
            _ => false,
        }));
        assert_eq!(result.details["summary"]["ready"].as_u64(), Some(1));
        assert_eq!(
            result.details["plan"]["items"][0]["cell"].as_str(),
            Some("B1")
        );
    }

    #[test]
    fn run_xlsx_form_honours_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("模板.xlsx"), sample_xlsx()).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let error = run_xlsx_form(
            dir.path(),
            json!({"action": "preview", "template": "模板.xlsx", "items": []}),
            Some(&token),
        )
        .unwrap_err();
        assert!(error.message.contains("已取消"));
    }
}
