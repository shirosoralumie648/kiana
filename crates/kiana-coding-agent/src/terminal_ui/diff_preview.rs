//! 把整份文件生成的 unified diff 渲染成带行号、上下文和行内改动的预览。
//! 对话折叠预览、展开视图和审批卡共用这里的解析与排版。
use super::clean;
use serde_json::Value;

mod card;
mod parse;
mod render;

pub(crate) use card::render_card_overview;
pub(crate) use render::{counts, render_compact, render_full, render_text};

const CONTEXT_LINES: usize = 2;

#[derive(Clone, Debug)]
pub(crate) struct FileChange {
    pub path: String,
    pub kind: String,
    pub move_path: Option<String>,
    pub diff: Option<String>,
    pub error: Option<String>,
}

impl FileChange {
    pub(crate) fn header(&self) -> String {
        let kind = match self.kind.as_str() {
            "add" => "写入",
            "delete" => "删除",
            _ => "修改",
        };
        match &self.move_path {
            Some(dest) => format!("{kind}  {} → {dest}", self.path),
            None => format!("{kind}  {}", self.path),
        }
    }
}

pub(crate) fn parse_changes(item: &Value) -> Vec<FileChange> {
    item["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| FileChange {
            path: clean(change["path"].as_str().unwrap_or_default()),
            kind: change["kind"]["type"]
                .as_str()
                .unwrap_or("update")
                .to_owned(),
            move_path: change["kind"]["move_path"]
                .as_str()
                .map(clean)
                .filter(|s| !s.is_empty()),
            diff: change["diff"].as_str().map(str::to_owned),
            error: change["previewError"].as_str().map(str::to_owned),
        })
        .collect()
}
