//! 占位省略行（如 `// ... rest of code unchanged ...`）写入防护（#429）。
//!
//! 规则：
//! - 只匹配**整行 trim 后都是占位内容**的行（允许外层注释符号与首尾省略号）；
//! - 新内容里出现了原文件已有的占位行不拦（本来就写这句话的文件照常可改）；
//! - 散文句（如“这里的规则是其余不变即可”）不是整行占位短语，不拦。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

/// 英文整行占位短语（小写、剥掉注释符号和首尾省略号后的精确文本）。
const EN_PLACEHOLDER_PHRASES: &[&str] = &[
    "rest of code unchanged",
    "rest of the code unchanged",
    "rest of file unchanged",
    "rest of the file unchanged",
    "rest of the code remains unchanged",
    "rest of code remains unchanged",
    "rest of the file remains unchanged",
    "rest of file remains unchanged",
    "rest unchanged",
    "remaining code unchanged",
    "remaining code remains unchanged",
    "remaining code omitted",
    "remaining code is unchanged",
    "rest of code is unchanged",
    "rest of the code is unchanged",
    "remainder unchanged",
    "remainder of code unchanged",
    "existing code",
    "existing code unchanged",
    "existing code remains",
    "existing code remains unchanged",
    "code unchanged",
    "code remains unchanged",
    "other code unchanged",
    "other code remains unchanged",
    "other code omitted",
    "unchanged code",
    "keep existing code",
    "rest of code same",
    "rest of code stays the same",
];

/// 中文整行占位短语（剥掉注释符号和首尾省略号后的精确文本）。
const ZH_PLACEHOLDER_PHRASES: &[&str] = &[
    "其余代码不变",
    "其余不变",
    "其余代码保持不变",
    "其余保持不变",
    "其余部分不变",
    "其余代码省略",
    "其余省略",
    "其余内容不变",
    "其他代码不变",
    "其他代码保持不变",
    "其他代码省略",
    "后面的代码不变",
    "后面的代码省略",
    "下方代码不变",
    "下方代码省略",
    "以下代码省略",
    "以下代码不变",
    "中间代码省略",
    "已有代码不变",
    "原有代码不变",
    "原有代码保留",
];

/// 去掉整行外层的注释符号（`//`、`#`、`--`、`<!--`、`/*` 等）与首尾空白，返回 `(正文, 是否带注释符号)`。
fn strip_comment_wrappers(line: &str) -> (String, bool) {
    let mut text = line.trim();
    let mut had_comment = false;
    for prefix in ["<!--", "//", "/*", "--", "#"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim_start();
            had_comment = true;
            break;
        }
    }
    for suffix in ["-->", "*/"] {
        if let Some(rest) = text.strip_suffix(suffix) {
            text = rest.trim_end();
            had_comment = true;
        }
    }
    // `*` 是块注释续行的行首前缀（如 `* ... rest unchanged ...`）；后面紧跟空白才剥，避免误剥乘法。
    if let Some(rest) = text.strip_prefix('*')
        && rest.starts_with(char::is_whitespace)
    {
        text = rest.trim_start();
        had_comment = true;
    }
    (text.to_string(), had_comment)
}

/// 去掉注释符号与首尾空白/省略号后的核心短语。
fn placeholder_core(line: &str) -> (String, bool) {
    let (text, had_comment) = strip_comment_wrappers(line);
    let trimmed_phrase = text.trim_matches(|c: char| {
        c == '.' || c == '…' || c == '。' || c == '，' || c == ',' || c.is_whitespace()
    });
    (trimmed_phrase.to_string(), had_comment)
}

/// 整行只有省略号（可带注释包裹），如 `// ...`、`<!-- ... -->`、`…`。
/// 注意必须在剥掉省略号之前判断，不能对 `placeholder_core` 的结果调用。
fn is_bare_ellipsis(line: &str) -> bool {
    let (body, _) = strip_comment_wrappers(line);
    let body = body.trim_matches(|c: char| c == '。' || c == '，' || c == ',' || c.is_whitespace());
    let mut dots = 0usize;
    let mut ellipses = 0usize;
    for ch in body.chars() {
        match ch {
            '.' => dots += 1,
            '…' => ellipses += 1,
            ch if ch.is_whitespace() => {}
            _ => return false,
        }
    }
    dots >= 3 || ellipses >= 1
}

/// 判断某一行是否是“语义占位短语行”（整行精确匹配，不含散文句）。
fn semantic_placeholder(line: &str, is_doc: bool) -> Option<bool> {
    let (core, had_comment) = placeholder_core(line);
    if core.is_empty() {
        return None;
    }
    if EN_PLACEHOLDER_PHRASES.contains(&core.to_ascii_lowercase().as_str()) {
        // 文档正文里孤立的一行英文短句不强制拦（无注释符号也无省略号时）。
        let has_ellipsis = line.contains("...") || line.contains('…');
        if is_doc && !had_comment && !has_ellipsis {
            return None;
        }
        return Some(true);
    }
    if ZH_PLACEHOLDER_PHRASES.contains(&core.as_str()) {
        let has_ellipsis = line.contains("...") || line.contains('…');
        if is_doc && !had_comment && !has_ellipsis {
            return None;
        }
        return Some(true);
    }
    None
}

fn is_doc_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "md" | "markdown" | "mdx" | "txt" | "rst" | "adoc"
            )
        })
}

/// 若 `new_content` 含原文件没有的新增占位行，返回给模型的错误说明；否则 `None`。
/// `old_content` 为覆盖前的原文件全文（不存在的新文件传 `""`，此时新文件含占位也照拦）。
pub(crate) fn find_placeholder_line(
    path: &Path,
    old_content: &str,
    new_content: &str,
) -> Option<String> {
    let is_doc = is_doc_path(path);
    let old_trimmed: Vec<&str> = old_content.lines().map(str::trim).collect();
    let old_lines = old_content.lines().count();
    let new_lines = new_content.lines().count();
    let shrunk_below_half = old_lines >= 4 && new_lines * 2 < old_lines;

    for (idx, line) in new_content.lines().enumerate() {
        let trimmed = line.trim();
        if old_trimmed.contains(&trimmed) {
            continue;
        }
        if semantic_placeholder(line, is_doc).is_some() {
            return Some(format_placeholder_error(idx + 1, trimmed));
        }
        if is_bare_ellipsis(line) && !is_doc && shrunk_below_half {
            return Some(format_placeholder_error(idx + 1, trimmed));
        }
    }
    None
}

fn format_placeholder_error(line_no: usize, line: &str) -> String {
    format!(
        "Refusing to write: line {line_no} is a placeholder omission (`{line}`) that is not in the \
         original file; writing it would silently delete the remaining code. Write the complete \
         content with all original code included, or use edit to replace only the sections you want \
         to change. (Placeholder lines already present in the original file are allowed.) If you \
         intentionally need this exact placeholder line, re-submit the same call unchanged once to \
         confirm."
    )
}

/// 覆盖后行数是否“少了一大半或明显缩水”：返回 `(old_lines, new_lines)` 供提示拼接。
pub(crate) fn significant_line_loss(
    old_content: &str,
    new_content: &str,
) -> Option<(usize, usize)> {
    let old_lines = old_content.lines().count();
    let new_lines = new_content.lines().count();
    if old_lines == 0 {
        return None;
    }
    let halved = new_lines * 2 < old_lines;
    let thirty_pct_and_20 = old_lines.saturating_sub(new_lines) * 10 >= old_lines * 3
        && old_lines.saturating_sub(new_lines) >= 20;
    if halved || thirty_pct_and_20 {
        Some((old_lines, new_lines))
    } else {
        None
    }
}

/// 一次“原样重提”确认：按目标路径 + 新内容指纹记录被拦过的写入。
#[derive(Clone, Copy, PartialEq, Eq)]
struct ConfirmKey {
    path_hash: u64,
    content_hash: u64,
    content_len: usize,
}

fn confirm_key(path: &Path, new_content: &str) -> ConfirmKey {
    let mut path_hasher = DefaultHasher::new();
    path.hash(&mut path_hasher);
    let mut content_hasher = DefaultHasher::new();
    new_content.hash(&mut content_hasher);
    ConfirmKey {
        path_hash: path_hasher.finish(),
        content_hash: content_hasher.finish(),
        content_len: new_content.len(),
    }
}

/// 最多记住的待确认写入条数，防止长会话里无限增长。
const MAX_CONFIRMED_PLACEHOLDERS: usize = 256;

fn confirmed_placeholders() -> &'static Mutex<Vec<ConfirmKey>> {
    static CONFIRMED: OnceLock<Mutex<Vec<ConfirmKey>>> = OnceLock::new();
    CONFIRMED.get_or_init(|| Mutex::new(Vec::new()))
}

fn lock_confirmed() -> std::sync::MutexGuard<'static, Vec<ConfirmKey>> {
    confirmed_placeholders()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// `edit` 写盘前占位检查：命中即返回错误文案，不写盘。
/// 被拒后把同一调用原样再提交一次即确认写入（仅放行一次，随后从确认表移除）。
pub(crate) fn reject_new_placeholders(
    path: &Path,
    old_content: &str,
    new_content: &str,
) -> Result<(), String> {
    reject_new_placeholders_batch(&[(path, old_content, new_content)])
}

/// 多文件（`apply_patch`）批量占位检查：任意文件命中即整体拒绝且不写盘；
/// 原样再提交一次时，之前已确认的同一写入放行并消费确认记录。
pub(crate) fn reject_new_placeholders_batch(items: &[(&Path, &str, &str)]) -> Result<(), String> {
    let mut confirmed = lock_confirmed();
    let mut first_error: Option<String> = None;
    let mut remember: Vec<ConfirmKey> = Vec::new();
    let mut consume: Vec<ConfirmKey> = Vec::new();
    for &(path, old_content, new_content) in items {
        let Some(message) = find_placeholder_line(path, old_content, new_content) else {
            continue;
        };
        let key = confirm_key(path, new_content);
        if confirmed.contains(&key) {
            consume.push(key);
        } else {
            remember.push(key);
            if first_error.is_none() {
                first_error = Some(message);
            }
        }
    }
    if let Some(message) = first_error {
        for key in remember {
            if confirmed.contains(&key) {
                continue;
            }
            if confirmed.len() >= MAX_CONFIRMED_PLACEHOLDERS {
                confirmed.remove(0);
            }
            confirmed.push(key);
        }
        return Err(message);
    }
    if !consume.is_empty() {
        confirmed.retain(|key| !consume.contains(key));
    }
    Ok(())
}

/// `write` 工具：先做占位防护再落盘，返回拼到成功文案末尾的行数提示后缀。
pub(crate) async fn guarded_write_file(
    operations: &dyn crate::write::WriteOperations,
    real_path: &Path,
    content: &str,
    bytes: &[u8],
    old_text: Option<&str>,
    check_prior: bool,
) -> Result<String, kiana_agent_core::AgentToolError> {
    let fallback_old_text = if old_text.is_none() && check_prior {
        let old_bytes = match operations.remote() {
            Some(remote) => crate::read::ReadOperations::read_file(remote, real_path)
                .await
                .ok(),
            None => tokio::fs::read(real_path).await.ok(),
        };
        old_bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };
    let old_text = old_text.or(fallback_old_text.as_deref());
    if let Err(message) = reject_new_placeholders(real_path, old_text.unwrap_or(""), content) {
        return Err(kiana_agent_core::AgentToolError {
            message,
            name: None,
            stack: None,
        });
    }
    operations
        .write_bytes(real_path, bytes)
        .await
        .map_err(|error| kiana_agent_core::AgentToolError {
            message: error.message,
            name: None,
            stack: None,
        })?;
    Ok(old_text
        .and_then(|old| significant_line_loss(old, content))
        .map(|(old_n, new_n)| {
            format!(
                " (original {old_n} lines, now {new_n} lines；原文件 {old_n} 行，现写入 {new_n} 行)"
            )
        })
        .unwrap_or_default())
}

/// 构造 `write` 成功结果（使用相对项目根的实际路径与 diff fallback details，追加行数提示后缀）。
pub(crate) fn build_write_result(
    path: &str,
    fallback: Option<&'static str>,
    extra: &str,
) -> kiana_agent_core::AgentToolResult<kiana_ai::types::JsonValue> {
    use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
    kiana_agent_core::AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: format!("Successfully wrote to {path}{extra}"),
            text_signature: None,
        })],
        details: fallback.map_or(
            JsonValue::Null,
            |reason| serde_json::json!({ "diffFallback": reason }),
        ),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}
