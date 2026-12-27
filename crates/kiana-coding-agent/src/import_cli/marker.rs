//! 全局指令的导入标记块：生成、定位与移除。

use super::util::{sha256_text, short_hash};

#[derive(Clone, Debug)]
pub struct AppendPlan {
    pub new_content: String,
    pub marker_hash: String,
    pub sep: String,
    pub block_digest: String,
}

#[derive(Clone, Debug)]
pub struct BlockRange {
    pub start: usize,
    pub end: usize,
    pub body_digest: String,
}

pub fn marker_hash(import_id: &str, item_id: &str) -> String {
    short_hash(&format!("{import_id}:{item_id}"))
}

pub fn plan_append(
    existing: Option<&str>,
    import_id: &str,
    item_id: &str,
    content: &str,
) -> AppendPlan {
    let existing = existing.unwrap_or("");
    let body = content.trim_end_matches(['\r', '\n']);
    let hash = marker_hash(import_id, item_id);
    let start = format!("<!-- kiana-import:{import_id}:{hash}:start -->");
    let end = format!("<!-- kiana-import:{import_id}:{hash}:end -->");
    let sep = if existing.is_empty() {
        ""
    } else if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let block = format!("{start}\n{body}\n{end}\n");
    AppendPlan {
        new_content: format!("{existing}{sep}{block}"),
        marker_hash: hash,
        sep: sep.to_string(),
        block_digest: sha256_text(body),
    }
}

pub fn find_block(content: &str, import_id: &str, hash: &str) -> Option<BlockRange> {
    let start_marker = format!("<!-- kiana-import:{import_id}:{hash}:start -->");
    let end_marker = format!("<!-- kiana-import:{import_id}:{hash}:end -->");
    let mut line_start = 0usize;
    let mut block_start: Option<(usize, usize)> = None;
    while line_start < content.len() {
        let rest = &content[line_start..];
        let (line_end, next_start) = match rest.find('\n') {
            Some(offset) => (line_start + offset, line_start + offset + 1),
            None => (content.len(), content.len()),
        };
        let raw_line = &content[line_start..line_end];
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some((start, body_start)) = block_start {
            if line.trim() == end_marker {
                let raw_body = &content[body_start..line_start];
                let body = raw_body
                    .strip_suffix("\r\n")
                    .or_else(|| raw_body.strip_suffix('\n'))
                    .unwrap_or(raw_body);
                return Some(BlockRange {
                    start,
                    end: next_start,
                    body_digest: sha256_text(body),
                });
            }
        } else if line.trim() == start_marker {
            block_start = Some((line_start, next_start));
        }
        line_start = next_start;
    }
    None
}

pub fn remove_block(content: &str, import_id: &str, hash: &str, sep: &str) -> Option<String> {
    let range = find_block(content, import_id, hash)?;
    let mut before = &content[..range.start];
    let after = &content[range.end..];
    if !sep.is_empty() && before.ends_with(sep) {
        before = &before[..before.len() - sep.len()];
    }
    Some(format!("{before}{after}"))
}
