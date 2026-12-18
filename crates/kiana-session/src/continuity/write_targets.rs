//! Extract affected paths for checkpoint bookkeeping.

use super::*;

/// 一次工具执行是否应记录 agent 写入的路径。
pub fn written_path_from_args(tool_name: &str, args: &JsonValue) -> Option<String> {
    written_paths_from_args(tool_name, args).into_iter().next()
}

/// 一次工具执行实际写入的全部路径（顺序稳定、去重）。
///
/// - `write`/`edit`/`multi_edit` 等使用显式 `path`/`file_path` 参数；
/// - `apply_patch` 的 schema 只有 `patch` 文本，因此解析
///   `*** Add File:` / `*** Update File:` / `*** Delete File:` / `*** Move to:`
///   头。旧版 patch（无 `*** Begin Patch`）同样按行首匹配。
pub fn written_paths_from_args(tool_name: &str, args: &JsonValue) -> Vec<String> {
    let tool = tool_name.to_ascii_lowercase();
    if tool == "apply_patch" {
        let Some(patch) = args.get("patch").and_then(JsonValue::as_str) else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        for line in patch.lines() {
            let trimmed = line.trim_start();
            let path = [
                "*** Add File:",
                "*** Update File:",
                "*** Delete File:",
                "*** Move to:",
            ]
            .iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix));
            let Some(path) = path else {
                continue;
            };
            let path = path.trim();
            if !path.is_empty() && !paths.iter().any(|existing| existing == path) {
                paths.push(path.to_string());
            }
        }
        return paths;
    }
    if !matches!(
        tool.as_str(),
        "write" | "edit" | "multi_edit" | "write_file" | "create_file"
    ) {
        return Vec::new();
    }
    args.get("path")
        .or_else(|| args.get("file_path"))
        .or_else(|| args.get("filePath"))
        .and_then(JsonValue::as_str)
        .map(|path| vec![path.to_string()])
        .unwrap_or_default()
}
