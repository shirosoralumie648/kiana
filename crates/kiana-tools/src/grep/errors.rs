//! `grep` 子进程非 0/1 退出时的错误分类：正则错误给出原因与改法；带 `path_filter` 时
//! 绝不回显原始 stderr（其中可能含被隐藏的文件名），只给出错误类别。

use super::js_exit_code;

/// 本地或远端 `rg` 退出码非 0/1 时的模型可读错误消息。
pub(super) fn grep_error_message(
    stderr: &str,
    exit_code: Option<i32>,
    filtered: bool,
    remote: bool,
) -> String {
    let trimmed = kiana_json::js_string::js_trim(stderr);
    let prefix = if remote {
        format!(
            "Remote ripgrep exited with code {}",
            js_exit_code(exit_code)
        )
    } else {
        format!("ripgrep exited with code {}", js_exit_code(exit_code))
    };
    if let Some(regex_message) = regex_error_message(trimmed, filtered) {
        return format!("{prefix}: {regex_message}");
    }
    if !filtered {
        return if trimmed.is_empty() {
            prefix
        } else {
            trimmed.to_string()
        };
    }
    if trimmed.is_empty() {
        return prefix;
    }
    format!("{prefix} ({})", non_regex_category(trimmed))
}

fn non_regex_category(stderr: &str) -> &'static str {
    if stderr.contains("error parsing glob") {
        "invalid glob pattern; file paths hidden"
    } else if stderr.contains("Permission denied") || stderr.contains("os error 13") {
        "permission denied; file paths hidden"
    } else if stderr.contains("No such file or directory") || stderr.contains("os error 2") {
        "file or directory not found; file paths hidden"
    } else {
        "IO or file access error; file paths hidden"
    }
}

/// 操作系统/文件访问错误特征：出现这些片段说明 stderr 可能混有文件名，不能当正则诊断回显。
const OS_ERROR_MARKERS: &[&str] = &[
    "Permission denied",
    "os error",
    "No such file",
    "IO error",
    "Operation not permitted",
    "Is a directory",
    "Not a directory",
    "Input/output error",
    "Too many levels of symbolic links",
    "Read-only file system",
];

/// 从 stderr 中提取 ripgrep 正则错误的原因与对应改法；非正则错误返回 `None`。
///
/// 只取 `error: ...` 行或 `the literal ... is not allowed in a regex` 行作为原因。
/// `filtered` 为真时文件名可能含换行并伪造 `error:` 或 `rg: regex parse error:`，因此额外要求：
/// 全文不含 OS/IO 错误特征、所有 `rg:` 行只能是正则解析头或 literal 诊断，且 `error:` 原因行
/// 必须出现在正则解析头之后；不满足就返回 `None`，交由调用方走脱敏分类。
fn regex_error_message(stderr: &str, filtered: bool) -> Option<String> {
    if filtered
        && OS_ERROR_MARKERS
            .iter()
            .any(|marker| stderr.contains(marker))
    {
        return None;
    }
    let mut multiline =
        !filtered && stderr.contains("the literal \"\\n\" is not allowed in a regex");
    let mut has_parse_error = multiline;
    let mut in_parse_block = false;
    let mut reason = None;
    for line in stderr.lines() {
        let line = line.trim();
        if line.starts_with("rg: regex parse error:") || line.starts_with("regex parse error:") {
            has_parse_error = true;
            in_parse_block = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("rg: ") {
            if rest.starts_with("the literal ") && rest.ends_with("is not allowed in a regex") {
                if rest.contains("\"\\n\"") {
                    multiline = true;
                }
                has_parse_error = true;
                reason = Some(rest.to_string());
                continue;
            }
            if filtered {
                return None;
            }
        } else if filtered && line.starts_with("rg:") {
            return None;
        }
        if let Some(rest) = line.strip_prefix("error:") {
            let text = rest.trim();
            if !text.is_empty() {
                if filtered && !in_parse_block {
                    return None;
                }
                has_parse_error = true;
                reason = Some(text.to_string());
            }
        }
    }
    if !has_parse_error {
        return None;
    }
    let reason = reason.unwrap_or_else(|| "invalid regular expression".to_string());
    let hint = if reason.contains("look-around")
        || reason.contains("look-ahead")
        || reason.contains("look-behind")
    {
        "Look-around (lookahead/lookbehind) is not supported by the default regex engine. \
         Rewrite the pattern without look-around: for example, search for the fixed core text \
         (such as \"value_1_\") and use the read tool to check the following characters."
            .to_string()
    } else if multiline || reason.contains("multiline") {
        "grep searches line by line by default and cannot match newline characters directly. \
         Search for text from one line of the match first, then use the read tool (with offset/limit) \
         to read the surrounding lines and verify the multi-line content."
            .to_string()
    } else {
        "If you meant to search for literal text (such as an unescaped '(' or '['), set literal=true, \
         or escape regex metacharacters with a backslash."
            .to_string()
    };
    Some(format!("regex error: {reason}. {hint}"))
}
