//! PDF 资料记录摘要：把记录转成给模型看的文本和 `ReadToolDetails.pdf` 结构。

use serde_json::{Map, Value};

use super::pdf_records::{PdfFileRecord, PdfPageRecord};

const SUMMARY_LIMIT_CHARS: usize = 8_000;

fn compress_pages(pages: &[usize]) -> String {
    let mut ranges = Vec::new();
    let mut index = 0;
    while index < pages.len() {
        let start = pages[index];
        let mut end = start;
        while index + 1 < pages.len() && pages[index + 1] == end + 1 {
            index += 1;
            end = pages[index];
        }
        ranges.push(if start == end {
            start.to_string()
        } else {
            format!("{start}-{end}")
        });
        index += 1;
    }
    ranges.join("、")
}

fn describe_page(page: usize, record: &PdfPageRecord) -> String {
    let mode = record.mode.as_deref().unwrap_or("text");
    if mode == "image" && record.fragments.is_empty() {
        return format!("第 {page} 页 图片/扫描页（原图已保留，未提取文字与高亮样式）");
    }
    let ids: Vec<&str> = record
        .fragments
        .iter()
        .map(|fragment| fragment.id.as_str())
        .collect();
    let shown: Vec<&str> = ids.iter().take(8).copied().collect();
    let mut text = shown.join(" ");
    if ids.len() > shown.len() {
        text.push_str(&format!(" …等 {} 段", ids.len()));
    }
    if record.truncated {
        text.push_str("（本页已截断）");
    }
    if mode == "image" {
        format!("第 {page} 页 原图，已有片段 {text}")
    } else if text.is_empty() {
        format!("第 {page} 页 文字页")
    } else {
        format!("第 {page} 页 片段 {text}")
    }
}

/// 给模型看的资料记录摘要文本。
pub(crate) fn summary_text(
    record: &PdfFileRecord,
    previous: Option<&PdfFileRecord>,
    stale_previous: bool,
) -> String {
    let mut lines = vec![format!(
        "PDF 资料记录：{}（版本 {}，共 {} 页，maxPages={}，inlinePages={}）。",
        record.file,
        record.version.hash,
        record.version.pages,
        record.settings.max_pages,
        record.settings.inline_pages
    )];
    if stale_previous {
        lines.push(
            "文件已换版，旧引用失效，请重新读取；旧版本记录已标记 stale 并保留。".to_string(),
        );
    }
    if let Some(previous) = previous {
        let rendered: Vec<String> = previous
            .pages
            .iter()
            .filter(|(_, page)| page.status == "rendered")
            .map(|(page, page_record)| describe_page(*page, page_record))
            .collect();
        if !rendered.is_empty() {
            lines.push(format!(
                "已有资料记录（同一文件版本）：{}",
                rendered.join("；")
            ));
        }
    }
    let mut rendered = Vec::new();
    let mut truncated = Vec::new();
    let mut over_budget = Vec::new();
    let mut failed = Vec::new();
    let mut not_selected = Vec::new();
    for (page, page_record) in &record.pages {
        match page_record.status.as_str() {
            "rendered" => {
                rendered.push(describe_page(*page, page_record));
                if page_record.truncated {
                    truncated.push(*page);
                }
            }
            "over_budget" => over_budget.push(*page),
            "failed" => failed.push(format!(
                "{}（{}）",
                page,
                page_record.reason.as_deref().unwrap_or("未知原因")
            )),
            _ => not_selected.push(*page),
        }
    }
    if !rendered.is_empty() {
        lines.push(format!(
            "已渲染页（已渲染不代表已理解）：{}",
            rendered.join("；")
        ));
    }
    if !truncated.is_empty() {
        lines.push(format!(
            "已截断页：{}；请用 pages 参数分段读取这些页。",
            compress_pages(&truncated)
        ));
    }
    if !over_budget.is_empty() {
        lines.push(format!(
            "因文本预算/页数上限未渲染页：{}；请用 pages 参数分段读取。",
            compress_pages(&over_budget)
        ));
    }
    if !failed.is_empty() {
        lines.push(format!(
            "读取失败页：{}；请重试或检查 PDF。",
            failed.join("；")
        ));
    }
    if !not_selected.is_empty() {
        lines.push(format!(
            "未选页：{}；需要时用 pages 参数选择这些页。",
            compress_pages(&not_selected)
        ));
    }
    if let Some(error) = &record.error {
        lines.push(format!("本次读取错误：{error}"));
    }
    lines.push(
        "片段编号 p{页码}-{序号} 是稳定引用，换个问题可用 read(path, pages=\"页码\") 回到同一页同一段。"
            .to_string(),
    );
    lines.push(
        "文字页如含颜色高亮，当前只保留页码和原文，不提取高亮颜色/坐标；扫描/图片页只保留页码和原图。补看文字页原图时，同一文件版本已有的文字片段仍保留。"
            .to_string(),
    );
    let mut text = lines.join("\n");
    if text.chars().count() > SUMMARY_LIMIT_CHARS {
        text = text.chars().take(SUMMARY_LIMIT_CHARS).collect();
    }
    text
}

/// 放进 `ReadToolDetails.pdf` 的结构化摘要。
pub(crate) fn summary_json(record: &PdfFileRecord, stale_previous: bool) -> Value {
    let mut pages = Map::new();
    for (page, page_record) in &record.pages {
        let mut entry = Map::new();
        entry.insert(
            "status".to_string(),
            Value::String(page_record.status.clone()),
        );
        if let Some(mode) = &page_record.mode {
            entry.insert("mode".to_string(), Value::String(mode.clone()));
        }
        if page_record.truncated {
            entry.insert("truncated".to_string(), Value::Bool(true));
        }
        if let Some(reason) = &page_record.reason {
            entry.insert("reason".to_string(), Value::String(reason.clone()));
        }
        let ids: Vec<Value> = page_record
            .fragments
            .iter()
            .map(|fragment| Value::String(fragment.id.clone()))
            .collect();
        if !ids.is_empty() {
            entry.insert("fragmentIds".to_string(), Value::Array(ids));
        }
        pages.insert(page.to_string(), Value::Object(entry));
    }
    let mut root = Map::new();
    root.insert("file".to_string(), Value::String(record.file.clone()));
    root.insert(
        "version".to_string(),
        serde_json::to_value(&record.version).unwrap_or(Value::Null),
    );
    root.insert(
        "settings".to_string(),
        serde_json::to_value(record.settings).unwrap_or(Value::Null),
    );
    root.insert("stale".to_string(), Value::Bool(record.stale));
    root.insert("stalePrevious".to_string(), Value::Bool(stale_previous));
    root.insert("pages".to_string(), Value::Object(pages));
    if let Some(error) = &record.error {
        root.insert("error".to_string(), Value::String(error.clone()));
    }
    Value::Object(root)
}
