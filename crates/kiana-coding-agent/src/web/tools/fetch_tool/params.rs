use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::types::AgentToolError;
use serde::Serialize;
use serde_json::Value;

use super::super::{strings_from_params, tool_error};
use super::trailer::{non_body_trailer, redirect_trailer};
use crate::web::fetch::{FetchFailure, FetchedPage, MAX_FETCH_URLS};

pub(super) fn parse_fetch_params(
    params: &Value,
) -> Result<(Vec<String>, Option<String>), AgentToolError> {
    if let Some(v) = params.get("url")
        && !v.is_null()
        && !v.is_string()
    {
        return Err(tool_error("`url` must be a string"));
    }
    let urls_from_array = match params.get("urls") {
        Some(v) if !v.is_null() => {
            let Some(arr) = v.as_array() else {
                return Err(tool_error("`urls` must be an array of strings"));
            };
            if arr.len() > MAX_FETCH_URLS {
                return Err(tool_error(format!(
                    "web_fetch accepts at most {MAX_FETCH_URLS} URLs per call"
                )));
            }
            let list = strings_from_params(params, "urls")?;
            if list.is_empty() { None } else { Some(list) }
        }
        _ => None,
    };
    let urls = match urls_from_array {
        Some(list) => list,
        None => {
            let s = params.get("url").and_then(Value::as_str).unwrap_or("");
            if s.trim().is_empty() {
                return Err(tool_error("web_fetch requires `url` or a non-empty `urls`"));
            }
            vec![s.to_owned()]
        }
    };
    let prompt = match params.get("prompt") {
        Some(v) if !v.is_null() => {
            let s = v
                .as_str()
                .ok_or_else(|| tool_error("`prompt` must be a string"))?;
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_owned())
            }
        }
        _ => None,
    };
    Ok((urls, prompt))
}

pub(super) fn choose_tool_cwd(session_cwd: &str, ctx_cwd: &Path) -> Option<PathBuf> {
    if !session_cwd.trim().is_empty() {
        Some(PathBuf::from(session_cwd))
    } else if !ctx_cwd.as_os_str().is_empty() {
        Some(ctx_cwd.to_path_buf())
    } else {
        None
    }
}

pub(super) fn tool_cwd(ctx: &Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>) -> PathBuf {
    if !kiana_tools::definition::is_missing_tool_context(ctx)
        && let Some(p) = choose_tool_cwd(ctx.session_manager().get_cwd(), ctx.cwd())
    {
        return p;
    }
    choose_tool_cwd("", ctx.cwd())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(super) fn tool_session_id(
    ctx: &Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
) -> Option<String> {
    if kiana_tools::definition::is_missing_tool_context(ctx) {
        return None;
    }
    let id = ctx.session_manager().get_session_id();
    if id.trim().is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WebFetchPageDetails {
    #[serde(flatten)]
    pub page: FetchedPage,
    pub extraction_applied: bool,
    pub body_status: &'static str,
    pub total_content_chars: usize,
    pub total_lines: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_text_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_in_workspace: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_persistence_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extraction_diagnostic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_persistence_error: Option<String>,
    /// Byte length of the rendered excerpt prefix in `page.content` (`0` when the
    /// content is only the opening or the full page). Used to shrink excerpts
    /// without touching the continuous opening when a batch is over budget.
    #[serde(skip)]
    pub excerpt_prefix_len: usize,
    #[serde(skip)]
    pub trailer: String,
}

#[derive(Serialize)]
pub(super) struct WebFetchDetails {
    pub pages: Vec<WebFetchPageDetails>,
    pub failures: Vec<FetchFailure>,
}

pub(super) fn count_lines(normalized: &str) -> usize {
    if normalized.is_empty() {
        0
    } else {
        normalized.split('\n').count()
    }
}

pub(super) fn fill_non_body_page(
    details: &mut WebFetchPageDetails,
    status: &'static str,
    normalized: &str,
) {
    let (zh_reason, en_reason) = if status == "scriptShell" {
        (
            "只返回了要求开启 JavaScript 的壳页面（JavaScript shell）",
            "a JavaScript shell page",
        )
    } else {
        ("转换后正文为空（empty）", "an empty body")
    };
    details.page.content = format!(
        "没拿到正文：该页面{zh_reason}。web_fetch 不执行 JavaScript，当前返回的也不是网页正文。\nThis page returned {en_reason} instead of readable page content; web_fetch does not run JavaScript."
    );
    details.page.truncated = false;
    details.extraction_applied = false;
    details.extraction_diagnostic = None;
    details.saved_text_path = None;
    details.saved_in_workspace = None;
    details.content_persistence_error = None;
    details.body_status = status;
    details.total_content_chars = normalized.chars().count();
    details.total_lines = count_lines(normalized);
    details.trailer = non_body_trailer();
}

pub(super) fn fill_redirect_page(details: &mut WebFetchPageDetails) {
    details.page.truncated = false;
    details.body_status = "redirect";
    details.extraction_applied = false;
    details.total_content_chars = details.page.content.chars().count();
    details.total_lines = count_lines(&details.page.content);
    details.trailer = redirect_trailer();
}
