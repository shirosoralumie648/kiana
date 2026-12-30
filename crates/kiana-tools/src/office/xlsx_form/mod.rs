//! Excel 模板填写：只读预览、写新输出副本、重新打开校验、疑似区域局部修复。
//!
//! 与 `office::xlsx` 的只读文本解析分开：`preview` 用结构化 XML 扫描工作簿；
//! `fill` 只改目标 sheet XML 里目标单元格的 `<c>` 片段，其他 ZIP 条目内容不动。

pub mod fill;
pub mod plan;
pub mod preview;
pub mod repair;
pub mod scan;
mod structure;
pub mod verify;
pub mod write;
pub mod xmltag;

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

pub const PLAN_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum XlsxFormError {
    #[error("参数不对：{0}")]
    InvalidArguments(String),
    #[error("读写文件失败：{0}")]
    Io(String),
    #[error("不是 xlsx 工作簿：{0}")]
    NotXlsx(String),
    #[error("ZIP 读写出错：{0}")]
    Zip(String),
    #[error("XML 出错：{0}")]
    Xml(String),
    #[error("计划文件有问题：{0}")]
    Plan(String),
    #[error("模板已变（sha256 不一致），请重新 preview：{0}")]
    TemplateChanged(String),
    #[error("输出摘要和计划记录不一致：{0}")]
    OutputChanged(String),
    #[error("已取消")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

/// 一次动作的结果：给模型看的可读文本 + 结构化 JSON。
#[derive(Debug, Clone)]
pub struct ActionOutcome {
    pub text: String,
    pub details: Value,
}

pub fn run_action(cwd: &Path, params: &Value) -> Result<ActionOutcome, XlsxFormError> {
    run_action_cancellable(cwd, params, None)
}

/// 同 [`run_action`]，额外接受取消令牌：各阶段都会检查，已取消返回
/// [`XlsxFormError::Cancelled`]。
pub fn run_action_cancellable(
    cwd: &Path,
    params: &Value,
    cancel: Option<&CancellationToken>,
) -> Result<ActionOutcome, XlsxFormError> {
    check_cancel(cancel)?;
    let Some(object) = params.as_object() else {
        return Err(XlsxFormError::InvalidArguments(
            "参数必须是一个 JSON 对象".to_string(),
        ));
    };
    let action = required_str(object, "action")?;
    match action {
        "preview" => preview::run(cwd, object, cancel),
        "fill" => fill::run(cwd, object, cancel),
        "verify" => verify::run(cwd, object, cancel),
        "repair" => repair::run(cwd, object, cancel),
        other => Err(XlsxFormError::InvalidArguments(format!(
            "不认识的 action `{other}`，可用：preview、fill、verify、repair"
        ))),
    }
}

/// 取消检查：令牌已取消时返回 [`XlsxFormError::Cancelled`]。
pub(crate) fn check_cancel(cancel: Option<&CancellationToken>) -> Result<(), XlsxFormError> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(XlsxFormError::Cancelled);
    }
    Ok(())
}

pub(crate) fn required_str<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, XlsxFormError> {
    match object.get(key) {
        Some(Value::String(text)) if !text.is_empty() => Ok(text.as_str()),
        _ => Err(XlsxFormError::InvalidArguments(format!(
            "缺少字符串参数 `{key}`"
        ))),
    }
}

pub(crate) fn optional_str<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

pub(crate) fn resolve_path(cwd: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

pub(crate) fn read_bytes(path: &Path, what: &str) -> Result<Vec<u8>, XlsxFormError> {
    std::fs::read(path)
        .map_err(|err| XlsxFormError::Io(format!("读{what} {} 失败：{err}", path.display())))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// 把 JSON 值转成单元格显示文本（和 xlsx 文本解析的读法一致）。
pub(crate) fn value_display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Null => String::new(),
        other => kiana_json::stringify(other),
    }
}

pub(crate) fn validate_value(value: &Value) -> Result<(), XlsxFormError> {
    match value {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(()),
        _ => Err(XlsxFormError::InvalidArguments(
            "value 只支持字符串、数字或布尔".to_string(),
        )),
    }
}

/// 解析 `A1` 或 `A1:B2`，返回 1-based 的 (r1, c1, r2, c2)。
pub(crate) fn parse_range_ref(reference: &str) -> Option<(u32, u32, u32, u32)> {
    let mut parts = reference.split(':');
    let first = parts.next()?;
    let second = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let (r1, c1) = crate::office::xlsx::parse_cell_ref(first)?;
    let (r2, c2) = match second {
        Some(part) => crate::office::xlsx::parse_cell_ref(part)?,
        None => (r1, c1),
    };
    Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
}

pub(crate) fn cell_ref(row: u32, col: u32) -> String {
    format!("{}{}", crate::office::xlsx::column_letter(col), row)
}

pub(crate) fn range_ref(r1: u32, c1: u32, r2: u32, c2: u32) -> String {
    if r1 == r2 && c1 == c2 {
        cell_ref(r1, c1)
    } else {
        format!("{}:{}", cell_ref(r1, c1), cell_ref(r2, c2))
    }
}

pub(crate) fn is_xlsx_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref(),
        Some("xlsx") | Some("xlsm")
    )
}

pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// plan_path 不能和 template / output 指同一个文件：内联 plan 与同名路径会互相覆盖。
pub(crate) fn check_plan_path(
    plan_path: Option<&Path>,
    template_path: &Path,
    output_path: Option<&Path>,
) -> Result<(), XlsxFormError> {
    let Some(plan_path) = plan_path else {
        return Ok(());
    };
    if same_path(plan_path, template_path)
        || output_path.is_some_and(|path| same_path(plan_path, path))
    {
        return Err(XlsxFormError::InvalidArguments(format!(
            "plan_path 不能和 template/output 是同一个文件：{}",
            plan_path.display()
        )));
    }
    Ok(())
}

/// repair 的路径前置检查：两份都得是 xlsx、不能同路径、输出父目录要在。
pub(crate) fn check_xlsx_pair(
    template_path: &Path,
    output_path: &Path,
) -> Result<(), XlsxFormError> {
    if !is_xlsx_path(template_path) {
        return Err(XlsxFormError::NotXlsx(format!(
            "只支持 .xlsx/.xlsm 模板：{}",
            template_path.display()
        )));
    }
    if !is_xlsx_path(output_path) {
        return Err(XlsxFormError::NotXlsx(format!(
            "只支持 .xlsx/.xlsm 输出：{}",
            output_path.display()
        )));
    }
    if same_path(template_path, output_path) {
        return Err(XlsxFormError::InvalidArguments(
            "output 不能和 template 是同一个文件（模板只读）".to_string(),
        ));
    }
    match output_path.parent() {
        Some(parent) if parent.is_dir() => Ok(()),
        _ => Err(XlsxFormError::InvalidArguments(format!(
            "output 的父目录不存在（不擅自建目录）：{}",
            output_path.display()
        ))),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "tests_more/tests.rs"]
mod tests_more;
